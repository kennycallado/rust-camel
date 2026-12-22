//! camel-language-rhai — Rhai script language for Camel Rust.
//!
//! Main types: `RhaiLanguage`, `RhaiExpression`, `RhaiPredicate`, `RhaiMutatingExpression`.
//! Read-only scripts access `body`, `headers`, `properties`, `header()`,
//! `property()`, `has_header()`, and `has_property()`; `set_header()`/
//! `set_property()` calls and mutating method calls on those roots (e.g.
//! `headers.clear()` — the diagnostic names the method and the root) are
//! rejected at create time — use a mutating script expression
//! (`headers["k"] = ...`) instead.
//!
//! # Resource Limits
//!
//! Scripts are bounded by configurable limits sourced from `[languages.rhai.limits]`
//! in `Camel.toml`. When absent, the rust-camel runtime defaults apply:
//!
//! | Limit | Default |
//! |---|---|
//! | `max-operations` | 100,000 |
//! | `max-string-size` | 1 MiB |
//! | `max-array-size` | 10,000 elements |
//! | `max-map-size` | 10,000 entries |
//! | `max-expression-depth` | 64 |
//! | `max-function-expression-depth` | 32 |
//! | `execution-timeout-ms` | 5,000 |
//!
//! Every limit is `Option<_>`; `None` means "use rust-camel runtime default" (no
//! default-lie per ADR-0011).
//!
//! ## Covered threats
//!
//! - Infinite loops (`loop {}`) — trip `max-operations` and `execution-timeout-ms`
//!   (whichever fires first).
//! - Oversized allocations — strings, arrays, maps each have size caps.
//! - Pathological nesting — expression and function-expression depths are bounded.
//!
//! ## Timeout caveat
//!
//! `execution-timeout-ms` wraps `eval_with_scope` in `tokio::time::timeout` +
//! `spawn_blocking`. When the timeout fires, the route future resolves to an
//! error, but the blocking thread may continue executing until the script
//! trips `max-operations` or finishes. This is the same partial-mitigation
//! caveat shared with the Boa engine.
//!
//! # Sandboxing
//!
//! Rhai scripts **cannot access the host filesystem, network APIs, or Rhai
//! module loading**. This sandbox is **unconditional** — there is no config
//! opt-out.
//!
//! Two structural layers enforce this:
//!
//! 1. **Compile time** — the Rhai `no_module` cargo feature (see root
//!    `Cargo.toml`) disables module loading across the entire crate graph.
//! 2. **Runtime** — engines are built via `Engine::new_raw()` plus an
//!    explicit `StandardPackage` registration. Unlike `Engine::new()`, this
//!    does not install a `FileModuleResolver`.
//!
//! Additionally, `eval` and `import` are registered as disabled symbols as
//! defense in depth (no-op safe if symbols are absent). If a future Rhai
//! package were to re-introduce module loading or dynamic evaluation, these
//! symbols would still be blocked to user scripts.
//!
//! What the sandbox is **not**:
//!
//! - It is not a CPU/memory cap. Those are separate resource limits; see
//!   rc-bpx.
//! - It does not block timing APIs (`sleep`, `timestamp`). Those remain part
//!   of `StandardPackage`; CPU/time-based DoS is covered by rc-bpx resource
//!   limits.
//! - It is not a side-channel defense (cache timing, memory layout). Out of
//!   scope.
//!
//! If your integration genuinely needs filesystem or network access from a
//! route script, use the explicit Camel components (`file:`, `http:`) with
//! their own runtime policies — do not attempt to bypass this sandbox.
//!
//! # Wall clock
//!
//! `now_ms()` returns wall-clock time as milliseconds since the UNIX epoch
//! (`i64`). It is always registered and opt-in at the call site, and its
//! result is outbound-storable. Wall-clock adjustments, including NTP
//! corrections, may cause `now_ms()` to step backward, so do not use it for
//! elapsed-time measurement or ordering; that remains `timestamp()`'s role
//! (monotonic `Instant`, inbound-only).
//!
//! This is deliberately distinct from `timestamp()`, which remains the
//! `StandardPackage` monotonic `std::time::Instant` clock. `timestamp()` is
//! still refused outbound by the converter guard (`source_type: "timestamp"`):
//! an `Instant` has no meaningful epoch representation.
//!
//! # Limitations
//!
//! - Resource limits (max operations, string/array/map sizes, expression
//!   depths) are enforced as denial-of-service protection, not as a sandbox.
//!   They are configurable — see [# Resource Limits](#resource-limits) above.
//! - The `body` variable mirrors the exchange body natively (task 2.2, B1):
//!   strings, JSON maps/arrays, blobs and unit for empty bodies. A streaming
//!   body binds as an access-aware refusal marker — any materializing read
//!   of it fails with a typed conversion error; the stream itself is never
//!   touched. See `docs/src/languages/rhai.md`.
//! - `trim()` is PURE: it returns the trimmed string and leaves the subject
//!   unchanged (`let y = x.trim();`). This is a breaking change from the stock
//!   `StandardPackage` in-place behavior (see task 3.2). Other string methods
//!   such as `replace` and `pad` still mutate the subject in place and return
//!   unit `()`. They do NOT return a new string. Call them as statements
//!   (`body.replace(",", "%2C");`). Never write
//!   `body = body.replace(...)` or `headers["k"] = headers["k"].replace(...)`:
//!   the right-hand side is unit, so the assignment stores unit. The body is
//!   cleared to `Empty` (unit maps back to the empty body) and a header entry
//!   becomes `Null`. See the `rhai_replace_*` tests and bd rc-2mjo.

use async_trait::async_trait;
use camel_api::{ErrorPosition, ExpressionErrorClass};
use camel_language_api::{
    Body, Exchange, Expression, IndexedPredicateError, Language, LanguageError, MutatingExpression,
    Predicate, PredicateGroup, RhaiLimitsConfig, Value,
};
use rhai::{
    AST, ASTFlags, Engine, OptimizationLevel, Scope,
    packages::{Package, StandardPackage},
};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tracing::debug;

mod binding_plan;
mod converter;
mod json;
mod stream_body;
mod string_shadow;
mod transaction;

use binding_plan::{BindingPlan, Container, ContainerPlan, ReaderView};
use converter::{dynamic_to_value, json_to_dynamic};
use stream_body::{StreamBodyRef, StreamCounters};
use transaction::{EntryDelta, map_deltas, rhai_values_differ, value_to_body};

/// Process-wide prebuilt `StandardPackage` module.
///
/// The standard surface is fixed for the lifetime of the process, so build and
/// index it once, then install the same shared module into every engine.
static STANDARD_PACKAGE: OnceLock<rhai::Shared<rhai::Module>> = OnceLock::new();

/// The prebuilt `StandardPackage` module shared by all engines.
fn standard_package_module() -> rhai::Shared<rhai::Module> {
    STANDARD_PACKAGE
        .get_or_init(|| StandardPackage::new().as_shared_module())
        .clone()
}

/// Process-wide prebuilt extensions module: stream-body guards plus the pure
/// `trim` shadow, composed once and installed into every engine.
static EXTENSIONS: OnceLock<rhai::Shared<rhai::Module>> = OnceLock::new();

/// The prebuilt guards + `trim` shadow module shared by all engines.
fn extensions_module() -> rhai::Shared<rhai::Module> {
    EXTENSIONS
        .get_or_init(|| {
            let mut module = stream_body::guard_module();
            // Shadow second so `trim` is layered on top of the guard surface.
            string_shadow::shadow_into(&mut module);
            module.build_index();
            let shared: rhai::Shared<rhai::Module> = module.into();
            shared
        })
        .clone()
}

/// Current wall-clock time as milliseconds since the UNIX epoch.
///
/// Saturates at `i64::MAX` if the elapsed time does not fit. Returns `0` if
/// the system clock is before the UNIX epoch (documented fallback); never
/// panics. Local copy of the same helper in `camel-language-simple` — language
/// crates do not depend on each other.
fn now_epoch_ms() -> i64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

// Test-only compile counter. Per-thread (via `thread_local!`) so parallel
// test execution does not perturb the counter that a single test observes.
// Incremented each time `engine.compile` is called from a `create_*`
// method. Read-only `create_*` calls compile TWICE (walk-AST at
// `OptimizationLevel::None` + exec-AST at `Simple`); the mutating path
// compiles once. The regression tests assert the counter delta per
// `create_*` call and 0 after N `evaluate`s — proving the AST is stored at
// create time and reused at eval time, not re-compiled.
#[cfg(test)]
thread_local! {
    pub(crate) static COMPILE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Test-only working-copy counter. Per-thread for the same reason as
// `COMPILE_COUNT`: parallel tests must not perturb the delta a single test
// observes. Incremented by [`RhaiLanguage::working_copy`], the single producer
// of the deep container copy pushed into an evaluation scope, so a
// reader-registration regression that deep-copies the snapshot becomes
// observable.
#[cfg(test)]
thread_local! {
    pub(crate) static SNAPSHOT_WORKING_COPIES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// Test-only: number of deep container copies performed by
/// [`RhaiLanguage::working_copy`] on this thread.
#[cfg(test)]
pub(crate) fn snapshot_working_copies() -> usize {
    SNAPSHOT_WORKING_COPIES.with(std::cell::Cell::get)
}

/// Result type for mutating eval (value + validated container deltas).
///
/// The two `Option<Vec<(String, EntryDelta)>>` slots are the validated header
/// and property deltas. `None` means the container is unmutated (skipped or
/// ruled out by `may_mutate`), so the caller leaves its original untouched;
/// otherwise the caller applies the deltas onto its recovered originals.
///
/// The body is `Option<Body>`: `None` means the script never assigned it, so
/// the caller must leave the original body (variant included) untouched.
type EvalMutResult = Result<
    (
        Value,
        Option<Vec<(String, EntryDelta)>>,
        Option<Vec<(String, EntryDelta)>>,
        Option<Body>,
    ),
    LanguageError,
>;

/// Resolved limits — every `Option<T>` folded to rust-camel runtime default.
///
/// `Copy` so the resolved snapshot can cross `spawn_blocking` 'static move
/// closures (async eval, predicate-group clause loop) without borrowing.
#[derive(Clone, Copy)]
struct ResolvedRhaiLimits {
    max_operations: u64,
    max_string_size: usize,
    max_array_size: usize,
    max_map_size: usize,
    max_expression_depth: u32,
    max_function_expression_depth: u32,
    max_call_levels: u32,
    execution_timeout_ms: u64,
}

/// Fold `RhaiLimitsConfig` (all-`Option<T>`) to concrete values using rust-camel
/// runtime defaults. Free function — NOT an inherent method on `RhaiLimitsConfig`
/// (orphan rule: type is defined in `camel-language-api`, this is `camel-language-rhai`).
fn resolve_rhai_limits(limits: &RhaiLimitsConfig) -> ResolvedRhaiLimits {
    ResolvedRhaiLimits {
        max_operations: limits.max_operations.unwrap_or(100_000),
        max_string_size: limits.max_string_size.unwrap_or(1_048_576),
        max_array_size: limits.max_array_size.unwrap_or(10_000),
        max_map_size: limits.max_map_size.unwrap_or(10_000),
        max_expression_depth: limits.max_expression_depth.unwrap_or(64),
        max_function_expression_depth: limits.max_function_expression_depth.unwrap_or(32),
        max_call_levels: limits.max_call_levels.unwrap_or(64),
        execution_timeout_ms: limits.execution_timeout_ms.unwrap_or(5_000),
    }
}

/// Map a rhai compile-time [`rhai::ParseError`] to a
/// [`LanguageError::ParseError`] with the configured limits in scope.
///
/// An `ExprTooDeep` error names BOTH resolved depth candidates in its reason
/// (`max-expression-depth {d} or max-function-expression-depth {f} exceeded`):
/// rhai raises one shared variant for either setting and cannot identify
/// which tripped, so the string lists candidates — it does NOT claim both
/// tripped. Recognized parse-time `LiteralTooLarge` labels map like the
/// eval-time mapper to `<limit-name> {resolved bound} exceeded` (the label is
/// used for classification only and never rendered); an unrecognized label
/// keeps rhai's own text verbatim, as does any other parse error.
fn compile_error_to_parse_error(
    e: &rhai::ParseError,
    script: &str,
    limits: &RhaiLimitsConfig,
) -> LanguageError {
    let r = resolve_rhai_limits(limits);
    let reason = match e.err_type() {
        rhai::ParseErrorType::ExprTooDeep => format!(
            "max-expression-depth {} or max-function-expression-depth {} exceeded",
            r.max_expression_depth, r.max_function_expression_depth
        ),
        rhai::ParseErrorType::LiteralTooLarge(label, _) => match label.as_str() {
            "Size of array literal" => format!("max-array-size {} exceeded", r.max_array_size),
            "Number of properties in object map literal" => {
                format!("max-map-size {} exceeded", r.max_map_size)
            }
            "Length of string" => format!("max-string-size {} exceeded", r.max_string_size),
            _ => e.to_string(),
        },
        _ => e.to_string(),
    };
    LanguageError::ParseError {
        expr: script.to_string(),
        reason,
    }
}

/// Classify a `rhai::EvalAltResult` by its innermost kind.
///
/// Payload-blind: classification keys on the variant shape only, never on
/// wrapped value text. A later mapping layer (change
/// `language-value-boundary` task 2.2) may inspect ONLY the dedicated guard
/// sentinel and the type-signature/type-list fields of
/// `ErrorFunctionNotFound`/`ErrorIndexingType` — never `ErrorRuntime`
/// payloads or `Display` text.
fn eval_alt_class(e: &rhai::EvalAltResult) -> ExpressionErrorClass {
    use rhai::EvalAltResult;
    match e.unwrap_inner() {
        EvalAltResult::ErrorArithmetic(..) => ExpressionErrorClass::Arithmetic,
        EvalAltResult::ErrorMismatchOutputType(..) | EvalAltResult::ErrorMismatchDataType(..) => {
            ExpressionErrorClass::TypeMismatch
        }
        EvalAltResult::ErrorFunctionNotFound(..) => ExpressionErrorClass::FunctionNotFound,
        EvalAltResult::ErrorTooManyOperations(_)
        | EvalAltResult::ErrorTooManyModules(_)
        | EvalAltResult::ErrorStackOverflow(_)
        | EvalAltResult::ErrorDataTooLarge(..)
        | EvalAltResult::ErrorTooManyVariables(_) => ExpressionErrorClass::Limit,
        EvalAltResult::ErrorTerminated(..) => ExpressionErrorClass::Timeout,
        EvalAltResult::ErrorParsing(..) => ExpressionErrorClass::Parse,
        _ => ExpressionErrorClass::Runtime,
    }
}

/// Map a rhai `ErrorDataTooLarge` category label to the contracted limit
/// detail: `<limit-name> <bound> exceeded` with lowercase-kebab names
/// matching the `RhaiLimitsConfig` keys. Only the dedicated label strings
/// emitted by the rhai engine are EXACT-matched; anything else falls back to
/// the name-only `"data-size limit exceeded"`. The raw engine label text is
/// never interpolated into the result.
fn data_too_large_detail(label: &str, limits: &ResolvedRhaiLimits) -> String {
    match label {
        "Length of string" => format!("max-string-size {} exceeded", limits.max_string_size),
        "Size of array/BLOB" | "Size of BLOB" => {
            format!("max-array-size {} exceeded", limits.max_array_size)
        }
        "Size of object map" => format!("max-map-size {} exceeded", limits.max_map_size),
        _ => "data-size limit exceeded".to_string(),
    }
}

/// Optional `detail` text for a `rhai::EvalAltResult`.
///
/// Redaction contract (ADR-0012, change `language-value-boundary`): value
/// bearing kinds (`ErrorArithmetic`, `ErrorRuntime`, `ErrorMismatchDataType`,
/// `ErrorIndexingType`, `ErrorPropertyNotFound`, ...) carry `None` — thrown
/// values and operands never reach the error. Only short operand-free
/// strings are attached for function-not-found, limit/timeout, and data-size
/// kinds; a limit detail names the limit and its configured bound.
fn eval_alt_detail(e: &rhai::EvalAltResult, limits: &ResolvedRhaiLimits) -> Option<String> {
    use rhai::EvalAltResult;
    match e.unwrap_inner() {
        EvalAltResult::ErrorFunctionNotFound(..) => Some("function not found".to_string()),
        EvalAltResult::ErrorTooManyOperations(_) => {
            Some(format!("max-operations {} exceeded", limits.max_operations))
        }
        EvalAltResult::ErrorDataTooLarge(label, ..) => Some(data_too_large_detail(label, limits)),
        EvalAltResult::ErrorStackOverflow(_) => Some(format!(
            "max-call-levels {} exceeded",
            limits.max_call_levels
        )),
        EvalAltResult::ErrorTooManyVariables(_) => Some("max-variables exceeded".to_string()),
        EvalAltResult::ErrorTooManyModules(_) => Some("max-modules exceeded".to_string()),
        EvalAltResult::ErrorTerminated(..) => Some("script terminated".to_string()),
        _ => None,
    }
}

/// Map a rhai `Position` to an [`ErrorPosition`].
///
/// `column: 0` means "top of the line" (rhai reports no column there);
/// `Position::NONE` maps to `None`.
fn to_error_position(p: rhai::Position) -> Option<ErrorPosition> {
    let line = u32::try_from(p.line()?).ok()?;
    let column = p
        .position()
        .map_or(0, |c| u32::try_from(c).unwrap_or(u32::MAX));
    Some(ErrorPosition { line, column })
}

/// Map an eval error, honoring the stream-refusal mapping first (task 2.2):
/// the guard sentinel and structured type-signature/type-list mentions of
/// `StreamBodyRef` become the `Body::Stream` conversion error; everything
/// else falls through to the structured 1.7 mapper.
fn eval_error(e: &rhai::EvalAltResult, target: &str, limits: &ResolvedRhaiLimits) -> LanguageError {
    stream_body::map_stream_refusal(e, target).unwrap_or_else(|| map_eval_alt(e, limits))
}

/// Map a `rhai::EvalAltResult` to a structured, redacted [`LanguageError`].
///
/// Classification uses the innermost error (`unwrap_inner`); position is the
/// deepest available (inner first, outer fallback).
fn map_eval_alt(e: &rhai::EvalAltResult, limits: &ResolvedRhaiLimits) -> LanguageError {
    use rhai::EvalAltResult;

    let inner = e.unwrap_inner();
    let position = to_error_position(inner.position().or_else(e.position()));
    // The `parse_json` exact-type guards resolve their call and raise a
    // mismatch tagged with the reserved expected label. Rewrite ONLY that
    // partition into the typed `LanguageError::TypeMismatch`; every other
    // mismatch keeps the `EvalFailure` mapping below (bd rc-2nx48).
    if let EvalAltResult::ErrorMismatchDataType(expected, actual, _) = inner
        && expected.as_str() == json::host::PARSE_JSON_GUARD_EXPECTED
        && PARSE_JSON_GUARD_ACTUALS.contains(&actual.as_str())
    {
        return LanguageError::TypeMismatch {
            expected: "string".to_string(),
            actual: actual.clone(),
            position,
        };
    }
    LanguageError::EvalFailure {
        class: eval_alt_class(e),
        position,
        detail: eval_alt_detail(e, limits),
    }
}

/// Static actual labels emitted by the `parse_json` exact-type guards.
///
/// Both the reserved expected label and one of these actual labels must match
/// before [`map_eval_alt`] rewrites an `ErrorMismatchDataType`, so no other
/// mismatch is reclassified.
const PARSE_JSON_GUARD_ACTUALS: [&str; 12] = [
    "blob",
    "map",
    "array",
    "json value",
    "json number",
    "i64",
    "f64",
    "bool",
    "()",
    "char",
    "FnPtr",
    "Instant",
];

/// Type name of a [`Value`] for `TypeMismatch` diagnostics. Type names only —
/// never runtime values.
fn value_type_name(v: &Value) -> &'static str {
    match v {
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "bool",
        Value::Null => "null",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Callee names that mutate the exchange — forbidden in read-only
/// expressions and predicates (change `language-value-boundary`, B4).
const READ_ONLY_MUTATION_FNS: [&str; 2] = ["set_property", "set_header"];

/// Root variable names whose **assignment** mutates the exchange — forbidden
/// in read-only expressions and predicates (task 3.4, rc-y0c8c).
///
/// This is deliberately conservative: no scope analysis is attempted, so a
/// local that shadows one of these names is rejected too. A read-only
/// expression cannot affect the exchange through a shadowing local, but the
/// false positive is documented and keeps the walk simple.
const READ_ONLY_MUTATION_ROOTS: [&str; 3] = ["body", "headers", "properties"];

/// Method names that mutate their receiver and are forbidden on read-only
/// roots (`headers.clear()`, `body.append("x")`).
///
/// These are the mutating (non-`pure`, `&mut`-receiver) method names rhai
/// 1.27 registers for `Map` (`set`, `clear`, `remove`, `mixin`, `fill_with`,
/// `drain`, `retain`) and string (`append`, `clear`, `remove`, `truncate`,
/// `pop`, `make_upper`, `make_lower`, `set`, `crop`, `replace`,
/// `pad`). Array/blob-exclusive names (`push`, `insert`, `splice`) are out
/// of scope (a `body` can bind as an array or blob — keeps current
/// behavior). Shared names are rejected regardless of the receiver's
/// runtime type; `+=` aliases already parse as assignments covered by the
/// `Stmt::Assignment` arm. `trim` is excluded: the engine shadows `trim` to
/// a pure by-value function (`string_shadow`, task 3.2), so `body.trim()`
/// is a pure read and stays accepted.
const READ_ONLY_MUTATION_METHODS: [&str; 15] = [
    "append",
    "clear",
    "crop",
    "drain",
    "fill_with",
    "make_lower",
    "make_upper",
    "mixin",
    "pad",
    "pop",
    "remove",
    "replace",
    "retain",
    "set",
    "truncate",
];

/// A read-only-surface mutation found by [`find_read_only_mutation`].
///
/// The three shapes carry distinct diagnostics: a forbidden callee, a
/// forbidden assignment, and a mutating method call must not share wording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadOnlyMutation {
    /// A forbidden setter callee (`set_property`/`set_header`).
    Callee(&'static str),
    /// An assignment whose root variable is a read-only container.
    Assignment(&'static str),
    /// A mutating method call on a read-only container, e.g. `headers.clear()`.
    Method(&'static str, &'static str),
}

/// Look up a forbidden read-only callee by name, if any.
///
/// Shared by both call shapes the walk can see (`Expr::FnCall`/`MethodCall`
/// and the bare-statement `Stmt::FnCall`), so the denylist is checked once.
fn forbidden_callee(name: &str) -> Option<&'static str> {
    READ_ONLY_MUTATION_FNS.iter().copied().find(|f| *f == name)
}

/// Look up a mutating read-only method by name, if any.
fn mutating_method(name: &str) -> Option<&'static str> {
    READ_ONLY_MUTATION_METHODS
        .iter()
        .copied()
        .find(|m| *m == name)
}

/// Scan a chain link's spine for a mutating method call.
///
/// The parent's kind decides what a child's `lhs` means: when the parent is a
/// `Dot`, `lhs` is the previous chain link; when the parent is an `Index`,
/// `lhs` is the bracket operand. `ASTFlags::BREAK` bounds a node's right
/// side only — a BREAK-flagged node's `rhs` is the bracket operand and is not
/// scanned, but its `lhs` is still scanned when `parent_is_dot`.
fn spine_mutating_method(expr: &rhai::Expr, parent_is_dot: bool) -> Option<&'static str> {
    match expr {
        rhai::Expr::MethodCall(call, ..) => mutating_method(call.name.as_str()),
        rhai::Expr::Dot(x, opts, ..) | rhai::Expr::Index(x, opts, ..) => {
            let lhs_scan = if parent_is_dot {
                spine_mutating_method(&x.lhs, true)
            } else {
                None
            };
            let rhs_scan = if opts.contains(ASTFlags::BREAK) {
                None
            } else {
                spine_mutating_method(&x.rhs, matches!(expr, rhai::Expr::Dot(..)))
            };
            lhs_scan.or(rhs_scan)
        }
        _ => None,
    }
}

/// Resolve a read-only method mutation rooted at a read-only container.
///
/// A dot/index node that is the right-hand side of a non-BREAK dot/index
/// parent is a merged operand+method node: its `lhs` is the parent's bracket
/// operand, not a receiver, and the parent's spine scan covers its method.
/// A node that itself carries `ASTFlags::BREAK` is a terminal bracket link —
/// its `rhs` is the bracket operand.
fn read_only_method_mutation(
    expr: &rhai::Expr,
    parent: Option<&rhai::ASTNode>,
) -> Option<(&'static str, &'static str)> {
    let (x, opts, expr_is_dot) = match expr {
        rhai::Expr::Dot(x, opts, ..) => (x, opts, true),
        rhai::Expr::Index(x, opts, ..) => (x, opts, false),
        _ => return None,
    };
    if let Some(rhai::ASTNode::Expr(
        rhai::Expr::Dot(parent, opts, ..) | rhai::Expr::Index(parent, opts, ..),
    )) = parent
        && !opts.contains(ASTFlags::BREAK)
        && std::ptr::eq(expr, &parent.rhs)
    {
        return None;
    }
    let root = assignment_root(&x.lhs)?;
    let root = READ_ONLY_MUTATION_ROOTS
        .iter()
        .copied()
        .find(|r| *r == root)?;
    if opts.contains(ASTFlags::BREAK) {
        return None;
    }
    let method = spine_mutating_method(&x.rhs, expr_is_dot)?;
    Some((root, method))
}

/// Resolve the root variable name of an assignment target.
///
/// Descends assignment sugar: `Expr::Variable` is the root; `Expr::Index`
/// and `Expr::Dot` borrow their `lhs` as the next link. Returns the root
/// name or `None` when the target is neither (for example a function-call
/// result, which cannot be an assignment target anyway).
fn assignment_root(expr: &rhai::Expr) -> Option<&str> {
    match expr {
        rhai::Expr::Variable(x, ..) => Some(x.1.as_str()),
        rhai::Expr::Index(x, ..) | rhai::Expr::Dot(x, ..) => assignment_root(&x.lhs),
        _ => None,
    }
}

/// Walk the whole AST (statements, expressions, nested script-function
/// bodies, blocks, `if`/`switch`/loop bodies) and return the first forbidden
/// mutation found, if any.
///
/// The walk must run on an **unoptimized** AST (see [`RhaiLanguage::compile_read_only`],
/// which compiles the walk-AST at `OptimizationLevel::None`): an optimizer
/// pass could otherwise fold away or reorder an assignment before the check.
///
/// Uses the rhai `internals` walker (`AST::walk`), which recurses through
/// every `Stmt`/`Expr` shape including dotted chains and method calls.
fn find_read_only_mutation(ast: &AST) -> Option<ReadOnlyMutation> {
    let mut found: Option<ReadOnlyMutation> = None;
    ast.walk(&mut |path: &[rhai::ASTNode]| {
        for (idx, node) in path.iter().enumerate() {
            match node {
                rhai::ASTNode::Expr(
                    rhai::Expr::FnCall(call, ..) | rhai::Expr::MethodCall(call, ..),
                ) => {
                    if let Some(forbidden) = forbidden_callee(call.name.as_str()) {
                        found = Some(ReadOnlyMutation::Callee(forbidden));
                        return false;
                    }
                }
                rhai::ASTNode::Stmt(rhai::Stmt::FnCall(call, ..)) => {
                    if let Some(forbidden) = forbidden_callee(call.name.as_str()) {
                        found = Some(ReadOnlyMutation::Callee(forbidden));
                        return false;
                    }
                }
                rhai::ASTNode::Stmt(rhai::Stmt::Assignment(x, ..)) => {
                    if let Some(root) = assignment_root(&x.1.lhs)
                        && let Some(forbidden) =
                            READ_ONLY_MUTATION_ROOTS.iter().find(|r| **r == root)
                    {
                        found = Some(ReadOnlyMutation::Assignment(forbidden));
                        return false;
                    }
                }
                rhai::ASTNode::Expr(expr @ (rhai::Expr::Dot(..) | rhai::Expr::Index(..))) => {
                    let parent = if idx == 0 { None } else { path.get(idx - 1) };
                    if let Some((root, method)) = read_only_method_mutation(expr, parent) {
                        found = Some(ReadOnlyMutation::Method(root, method));
                        return false;
                    }
                }
                _ => {}
            }
        }
        true
    });
    found
}

/// Build the create-time rejection reason for a read-only mutation.
///
/// Three distinct shapes, three distinct texts: a callee rejection names the
/// `set_*()` call, an assignment rejection names the container assignment,
/// and a method rejection names both the method and the mutated root. All
/// keep the `script:` hint that points at the mutating surface.
fn read_only_mutation_reason(mutation: ReadOnlyMutation) -> String {
    match mutation {
        ReadOnlyMutation::Callee(callee) => format!(
            "{callee}() cannot be used in a read-only expression; use a script: step and assign \
             with headers[\"k\"] = value, properties[\"k\"] = value, or body = value instead"
        ),
        ReadOnlyMutation::Assignment(root) => format!(
            "assignment to `{root}` is not allowed in a read-only expression; use a script: step \
             and assign with headers[\"k\"] = value, properties[\"k\"] = value, or body = value \
             instead"
        ),
        ReadOnlyMutation::Method(root, method) => format!(
            "`{method}()` mutates `{root}` and is not allowed in a read-only expression; use a \
             script: step and assign with headers[\"k\"] = value, properties[\"k\"] = value, or \
             body = value instead"
        ),
    }
}

/// An owned exchange snapshot for read-only evaluation: the converted `body`
/// plus the header and property maps. Every field is converted exactly once so
/// group evaluation can reuse the snapshot across clauses.
struct ExchangeSnapshot {
    body: rhai::Dynamic,
    headers: rhai::Map,
    properties: rhai::Map,
}

/// Rhai scripting language for rust-camel.
///
/// Read-only expressions and predicates have access to:
/// - `body` — exchange body, natively typed (string / map / array / blob /
///   unit); a streaming body binds as a refusal marker that fails any
///   materializing read
/// - `headers` — exchange headers as a Rhai Map
/// - `properties` — exchange properties as a Rhai Map
/// - `header(name)` — look up a header value by name
/// - `property(name)` — look up an exchange property by name
///
/// `set_header()` and `set_property()` are **rejected at create time** for
/// read-only expressions (parse error); they are also never registered on
/// the eval engine, so dynamic calls cannot slip through. Mutating method
/// calls on `body`/`headers`/`properties` (such as `headers.clear()`) are
/// rejected at create time too, naming the method and the root. To mutate the
/// exchange, use a mutating script expression with map assignment syntax
/// (see `RhaiMutatingExpression`).
///
/// ## Resource Limits
///
/// Limits are configurable via `[languages.rhai.limits]` in `Camel.toml`; see the
/// crate-level `# Resource Limits` section for knobs and defaults, and
/// `# Sandboxing` for the unconditional filesystem and network closure.
pub struct RhaiLanguage {
    limits: RhaiLimitsConfig,
}

impl RhaiLanguage {
    pub fn new() -> Self {
        Self::with_limits(RhaiLimitsConfig::default())
    }

    pub fn with_limits(limits: RhaiLimitsConfig) -> Self {
        Self { limits }
    }

    /// Create a base engine with all resource limits configured and host-OS
    /// reach structurally closed (no module resolver, no module-loading feature).
    ///
    /// Sandbox design (rc-d8f9):
    /// - `Engine::new_raw()` builds an engine with no global packages and no
    ///   module resolver — unlike `Engine::new()`, which installs
    ///   `FileModuleResolver`.
    /// - `StandardPackage` re-registers exactly the surface that `Engine::new()`
    ///   shipped (arithmetic, string, array, blob, map, time, math, logic) —
    ///   minus the resolver.
    /// - The `no_module` cargo feature (root Cargo.toml) disables module
    ///   loading at compile time across the whole crate graph.
    /// - `disable_symbol("eval")` / `disable_symbol("import")` retained as
    ///   defense in depth. They are no-op safe if the symbols are already
    ///   absent.
    ///
    /// This is unconditional — there is no opt-out. See
    /// `docs/superpowers/specs/2026-06-28-rc-d8f9-rhai-sandbox-design.md`.
    fn create_base_engine(limits: &RhaiLimitsConfig) -> Engine {
        let r = resolve_rhai_limits(limits);
        let mut engine = Engine::new_raw();
        engine.register_global_module(standard_package_module());
        // Shared JSON host module (task 1.5): registers `parse_json`/`to_json`
        // and the `json value`/`json number` wrapper surface. Rhai inserts
        // global-module functions at index 1, so the host module takes
        // precedence over the stock `StandardPackage` JSON helpers.
        engine.register_global_module(json::host::host_module());
        engine.set_max_expr_depths(
            r.max_expression_depth as usize,
            r.max_function_expression_depth as usize,
        );
        engine.set_max_operations(r.max_operations);
        engine.set_max_string_size(r.max_string_size);
        engine.set_max_array_size(r.max_array_size);
        engine.set_max_map_size(r.max_map_size);
        engine.set_max_call_levels(r.max_call_levels as usize);
        // Defense in depth — no-op safe if symbols already absent under no_module.
        engine.disable_symbol("eval");
        engine.disable_symbol("import");
        // Stream-body refusal guards (task 2.2, B1): the marker type plus
        // the registered guard surface (`to_string`, `to_debug`, the binary
        // operators over marker/scalar shapes). Compile-time engines get
        // them too — registrations have no effect on parsing or folding.
        //
        // Pure `trim` shadow (task 3.2): replaces the `StandardPackage`
        // in-place `trim(&mut ImmutableString)` so `trim()` returns the
        // trimmed string instead of mutating the subject and returning unit.
        // Both live in one process-wide module composed once.
        engine.register_global_module(extensions_module());
        // Wall-clock accessor (task 2.1): registered last; no StandardPackage
        // function is named `now_ms`, so no collision. `timestamp()` remains the
        // `StandardPackage` monotonic `Instant` clock and stays refused
        // outbound; `now_ms()` is plain epoch millis and converts as a number.
        engine.register_fn("now_ms", || -> i64 { now_epoch_ms() });
        engine
    }

    /// Convert the exchange body into the rhai `body` variable (task 2.2, B1).
    ///
    /// Eager variants bind natively: `Text`/`Xml` as strings, `Json` through
    /// the fallible inbound converter, `Empty` as unit, `Bytes` as a blob.
    /// `Stream` binds as an access-aware [`StreamBodyRef`] marker — no
    /// stream data is read and no handle crosses the boundary. Callers that
    /// evaluate a script must pair this with [`StreamCounters::of_dynamic`]
    /// (via [`bind_body`]) so the post-eval rule can observe the marker.
    fn body_to_dynamic(body: &Body, target: &str) -> Result<rhai::Dynamic, LanguageError> {
        Ok(match body {
            Body::Text(s) | Body::Xml(s) => rhai::Dynamic::from(s.clone()),
            Body::Json(v) => json_to_dynamic(v, target)?,
            Body::Empty => rhai::Dynamic::UNIT,
            Body::Bytes(b) => rhai::Dynamic::from(rhai::Blob::from(b.as_ref())),
            Body::Stream(_) => rhai::Dynamic::from(StreamBodyRef::new()),
            // Forward compatibility (Body is #[non_exhaustive]): an unknown
            // future variant must fail the inbound conversion, never bind as
            // a silent empty string.
            _ => {
                return Err(LanguageError::ConversionError {
                    source_type: "unrecognized Body variant".to_string(),
                    target: target.to_string(),
                });
            }
        })
    }

    /// Bind the `body` scope variable: the converted value plus, for a
    /// stream body, the marker's counters for the post-eval refusal check.
    /// Counters are borrowed before the marker enters the scope (plain `Arc`
    /// handles — no marker clone, `reads` stays 0).
    fn bind_body(body: &Body) -> Result<(rhai::Dynamic, Option<StreamCounters>), LanguageError> {
        let d = Self::body_to_dynamic(body, "body")?;
        let counters = StreamCounters::of_dynamic(&d);
        Ok((d, counters))
    }

    /// Convert the exchange into an owned snapshot: the `body` value plus the
    /// `headers` and `properties` maps, each converted EXACTLY ONCE.
    ///
    /// This is the single conversion site for group evaluation and the
    /// non-mutating eval path. A header, property, or body holding a JSON
    /// integer in `(i64::MAX, u64::MAX]` binds as the `json number` wrapper
    /// (bd rc-141om); inbound conversion refuses nothing else for serde_json
    /// values.
    fn snapshot(exchange: &Exchange) -> Result<ExchangeSnapshot, LanguageError> {
        // Body FIRST, then headers, then properties: this preserves the
        // pre-snapshot `eval_async` error precedence (body -> header entry ->
        // property entry) for an exchange with several unconvertible values.
        let body = Self::body_to_dynamic(&exchange.input.body, "body")?;
        let (headers, properties) = Self::snapshot_maps(exchange)?;
        Ok(ExchangeSnapshot {
            body,
            headers,
            properties,
        })
    }

    /// Convert only the header/property maps into an owned snapshot. Used by
    /// the stream-body group branch, which converts the body per clause (a
    /// marker clone is counted as a materializing read, so one marker must not
    /// be shared across clauses).
    fn snapshot_maps(exchange: &Exchange) -> Result<(rhai::Map, rhai::Map), LanguageError> {
        let mut headers = rhai::Map::new();
        for (k, v) in &exchange.input.headers {
            headers.insert(k.clone().into(), json_to_dynamic(v, "header entry")?);
        }

        let mut properties = rhai::Map::new();
        for (k, v) in &exchange.properties {
            properties.insert(k.clone().into(), json_to_dynamic(v, "property entry")?);
        }

        Ok((headers, properties))
    }

    /// The single named producer of a scope working copy: the deep clone of a
    /// shared snapshot container that a script may mutate. Call this once per
    /// container per evaluation and push the result into the [`Scope`]; every
    /// other snapshot access goes through the shared `Arc`.
    fn working_copy(map: &rhai::Map) -> rhai::Map {
        #[cfg(test)]
        SNAPSHOT_WORKING_COPIES.with(|c| c.set(c.get() + 1));
        map.clone()
    }

    /// Create a read-only eval engine with `header()` and `property()`
    /// registered as native readers. A new engine per eval avoids sharing
    /// mutable state between evaluations.
    ///
    /// `set_header()`/`set_property()` are deliberately NOT registered:
    /// read-only expressions reject them at create time (see
    /// [`RhaiLanguage::compile_read_only`]), and leaving them unregistered
    /// is the dynamic-call backstop.
    fn create_eval_engine(
        limits: &RhaiLimitsConfig,
        headers: Arc<rhai::Map>,
        properties: Arc<rhai::Map>,
    ) -> Engine {
        let mut engine = Self::create_base_engine(limits);
        Self::register_snapshot_readers(&mut engine, headers, properties);
        engine
    }

    /// Register the `header(name)`/`property(name)` snapshot readers on an
    /// engine. The readers hold the supplied snapshots through `Arc`, captured
    /// at snapshot time, so a later map assignment in a mutating script does
    /// not change what the readers return (task 3.3, M7): after
    /// `headers["k"] = "new"` a call to `header("k")` still returns the
    /// pre-run value, whereas the mutated map is what propagates back to the
    /// exchange.
    ///
    /// Registration performs no deep `rhai::Map` copy — only `Arc` clones —
    /// so one snapshot serves every reader plus every scope seed.
    fn register_snapshot_readers(
        engine: &mut Engine,
        headers: Arc<rhai::Map>,
        properties: Arc<rhai::Map>,
    ) {
        // Each container backs two closures: a value reader that clones only
        // the requested entry, and a presence reader that checks `contains_key`
        // so a present-but-null entry stays distinguishable from an absent one.
        let reader_headers = Arc::clone(&headers);
        let presence_headers = headers;

        let reader_properties = Arc::clone(&properties);
        let presence_properties = properties;

        engine.register_fn("header", move |name: String| -> rhai::Dynamic {
            reader_headers
                .get(name.as_str())
                .cloned()
                .unwrap_or(rhai::Dynamic::UNIT)
        });

        engine.register_fn("property", move |name: String| -> rhai::Dynamic {
            reader_properties
                .get(name.as_str())
                .cloned()
                .unwrap_or(rhai::Dynamic::UNIT)
        });

        engine.register_fn("has_header", move |name: String| -> bool {
            presence_headers.contains_key(name.as_str())
        });

        engine.register_fn("has_property", move |name: String| -> bool {
            presence_properties.contains_key(name.as_str())
        });
    }

    /// Register the JSON-backed readers used by the mutating path.
    ///
    /// `property()`/`header()` answer from a per-container [`ReaderView`]:
    /// materialised pre-run values first, then retained on-demand conversions,
    /// never from the post-write scope. `has_property()`/`has_header()` test
    /// pre-run containment on the JSON map and never convert.
    ///
    /// Error direction: [`eval_error`] maps rhai errors to [`LanguageError`],
    /// not the inverse, so the value readers register with rhai's native
    /// fallible signature (`Result<Dynamic, Box<EvalAltResult>>`). `lookup`'s
    /// `Err` arm is a converter failure (unreachable for `serde_json` values
    /// under the current JSON model) and collapses to a payload-blind
    /// `ErrorRuntime` with a unit payload — no value or key text reaches the
    /// error.
    fn register_mutating_readers(
        engine: &mut Engine,
        headers: Arc<ReaderView>,
        properties: Arc<ReaderView>,
    ) {
        let header_values = Arc::clone(&headers);
        let property_values = Arc::clone(&properties);

        engine.register_fn(
            "header",
            move |name: String| -> Result<rhai::Dynamic, Box<rhai::EvalAltResult>> {
                header_values
                    .lookup(name.as_str(), "header entry")
                    .map_err(|_| {
                        Box::new(rhai::EvalAltResult::ErrorRuntime(
                            rhai::Dynamic::UNIT,
                            rhai::Position::NONE,
                        ))
                    })
            },
        );

        engine.register_fn(
            "property",
            move |name: String| -> Result<rhai::Dynamic, Box<rhai::EvalAltResult>> {
                property_values
                    .lookup(name.as_str(), "property entry")
                    .map_err(|_| {
                        Box::new(rhai::EvalAltResult::ErrorRuntime(
                            rhai::Dynamic::UNIT,
                            rhai::Position::NONE,
                        ))
                    })
            },
        );

        engine.register_fn("has_header", move |name: String| -> bool {
            headers.contains(name.as_str())
        });

        engine.register_fn("has_property", move |name: String| -> bool {
            properties.contains(name.as_str())
        });
    }

    /// Register the test-only eval hooks on the mutating engine.
    ///
    /// A no-op unless the [`TestGate`] slot carries channels — production
    /// always holds `TestGate::disabled()`. The registered closures are
    /// `Send + Sync` (the workspace `rhai` build enables `sync`):
    /// `__eval_gate()` TAKES the channels out of the mutex before waiting, so
    /// no non-`Sync` receiver is captured across the rhai boundary. `entered`
    /// is set first, then the worker blocks on a bounded release wait.
    /// Watchdog expiry is a runtime FAILURE, never normal completion; a
    /// dropped sender is the unwind path and releases the worker cleanly.
    /// `__test_panic()` is registered alongside it as a deterministic way to
    /// unwind the worker.
    fn register_test_gate(engine: &mut Engine, gate: &TestGate) {
        let slot = Arc::clone(&gate.0);
        let has_channels = match slot.lock() {
            Ok(slot) => slot.is_some(),
            Err(_) => false,
        };
        if !has_channels {
            return;
        }
        engine.register_fn(
            "__eval_gate",
            move || -> Result<(), Box<rhai::EvalAltResult>> {
                let taken = match slot.lock() {
                    Ok(mut slot) => slot.take(),
                    Err(_) => None,
                };
                let Some(GateChannels {
                    entered,
                    release_rx,
                }) = taken
                else {
                    return Ok(());
                };
                entered.store(true, Ordering::SeqCst);
                match release_rx.recv_timeout(Duration::from_secs(30)) {
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Ok(()),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        Err(Box::new(rhai::EvalAltResult::ErrorRuntime(
                            rhai::Dynamic::from("eval gate watchdog expired".to_string()),
                            rhai::Position::NONE,
                        )))
                    }
                }
            },
        );
        engine.register_fn(
            "__test_panic",
            move || -> Result<(), Box<rhai::EvalAltResult>> {
                panic!("test-requested worker panic")
            },
        );
    }

    /// Compile a read-only expression or predicate under the two-AST
    /// discipline (change `language-value-boundary`, B4):
    ///
    /// 1. **Walk-AST** — compiled at `OptimizationLevel::None` on a
    ///    compile-scoped engine so no constant folding can hide or reorder a
    ///    forbidden setter call. The AST is walked
    ///    ([`find_read_only_mutation`]) and any `set_property`/`set_header`
    ///    call — an assignment whose root variable is `body`, `headers`, or
    ///    `properties`, or a mutating method call on one of those roots
    ///    (naming the method and the root) — is rejected at create time.
    /// 2. **Exec-AST** — a SECOND compilation at `OptimizationLevel::Simple`
    ///    (explicit Simple). This
    ///    is the AST that is cached and evaluated; task 2.2's
    ///    discarded-statement exemption depends on `Simple` folding.
    ///
    /// The walk-AST is validation-only and discarded after the check.
    fn compile_read_only(script: &str, limits: &RhaiLimitsConfig) -> Result<AST, LanguageError> {
        let mut walk_engine = Self::create_base_engine(limits);
        walk_engine.set_optimization_level(OptimizationLevel::None);
        let walk_ast = walk_engine.compile(script).map_err(|e| {
            debug!(error = %e, "rhai expression compile failed");
            compile_error_to_parse_error(&e, script, limits)
        })?;
        #[cfg(test)]
        COMPILE_COUNT.with(|c| c.set(c.get() + 1));

        if let Some(mutation) = find_read_only_mutation(&walk_ast) {
            return Err(LanguageError::ParseError {
                expr: script.to_string(),
                reason: read_only_mutation_reason(mutation),
            });
        }

        let mut exec_engine = Self::create_base_engine(limits);
        // Explicit `Simple` (not left to the engine default): task 2.2's
        // discarded-statement exemption (`body;` optimized away) depends on
        // this exact level.
        exec_engine.set_optimization_level(OptimizationLevel::Simple);
        let exec_ast = exec_engine.compile(script).map_err(|e| {
            debug!(error = %e, "rhai expression compile failed");
            compile_error_to_parse_error(&e, script, limits)
        })?;
        #[cfg(test)]
        COMPILE_COUNT.with(|c| c.set(c.get() + 1));
        Ok(exec_ast)
    }

    /// Sync eval for non-mutating expressions. Extracts exchange data into
    /// owned values, builds engine+scope, runs the pre-compiled AST, and
    /// returns the script's last expression value. Compilation happens at
    /// `create_*` time, never here.
    ///
    /// A stream body binds as the access-aware marker; the post-eval rule
    /// (task 2.2) refuses the evaluation when the script materialized the
    /// stream without a forgiving registered guard hit.
    fn eval_sync(
        ast: &rhai::AST,
        limits: &RhaiLimitsConfig,
        body: rhai::Dynamic,
        headers_map: rhai::Map,
        properties_map: rhai::Map,
    ) -> Result<Value, LanguageError> {
        // One `Arc` snapshot per container: the engine readers and the scope
        // working copy share the same snapshot.
        let headers = Arc::new(headers_map);
        let properties = Arc::new(properties_map);
        let engine =
            Self::create_eval_engine(limits, Arc::clone(&headers), Arc::clone(&properties));
        let resolved = resolve_rhai_limits(limits);
        Self::eval_with_engine(&engine, ast, body, headers, properties, &resolved)
    }

    /// Evaluate a pre-compiled read-only AST with an already-built eval engine.
    ///
    /// This is the shared tail of [`Self::eval_sync`] and the predicate-group
    /// clause loop: a fresh scope seeded from the shared snapshot, the
    /// post-eval stream-refusal rule, and the `dynamic_to_value` conversion.
    /// Keeping both callers on this helper preserves failure-contract parity.
    ///
    /// The containers arrive as `Arc` snapshots and the mutable scope values
    /// are created here, once per evaluation: [`Self::working_copy`] is the
    /// only deep copy, so the predicate-group clause loop gets fresh per-clause
    /// working copies by construction.
    fn eval_with_engine(
        engine: &Engine,
        ast: &rhai::AST,
        body: rhai::Dynamic,
        headers: Arc<rhai::Map>,
        properties: Arc<rhai::Map>,
        limits: &ResolvedRhaiLimits,
    ) -> Result<Value, LanguageError> {
        let mut scope = Scope::new();
        let stream = StreamCounters::of_dynamic(&body);
        scope.push("body", body);
        scope.push("headers", Self::working_copy(&headers));
        scope.push("properties", Self::working_copy(&properties));

        // eval_ast_with_scope reuses the pre-compiled AST — no re-parse per eval.
        // The AST was built once in `create_expression` / `create_predicate`.
        let result: rhai::Dynamic = engine
            .eval_ast_with_scope(&mut scope, ast)
            .map_err(|e| eval_error(&e, "value", limits))?;

        // POST-EVAL RULE: an unforgiven stream materialization refuses.
        if let Some(counters) = &stream {
            counters.refuse_if_unforgiven("value")?;
        }

        dynamic_to_value(result, "value")
    }

    /// Test-only: evaluate with an explicit plan override.
    ///
    /// `None` computes the plan from the AST (the same decision
    /// `create_mutating_expression` caches); `Some(plan)` runs that plan, which
    /// the equivalence oracle uses to force [`BindingPlan::all_full`] or a
    /// single forced container.
    #[cfg(test)]
    pub(crate) fn eval_mut_sync_with_plan(
        ast: &rhai::AST,
        plan_override: Option<&BindingPlan>,
        limits: &RhaiLimitsConfig,
        body: Body,
        headers: HashMap<String, Value>,
        properties: HashMap<String, Value>,
    ) -> EvalMutResult {
        match plan_override {
            Some(plan) => Self::eval_mut_sync(
                ast,
                plan,
                limits,
                &body,
                &Arc::new(headers),
                &Arc::new(properties),
                &TestGate::disabled(),
            ),
            None => {
                let computed = BindingPlan::compute(ast);
                Self::eval_mut_sync(
                    ast,
                    &computed,
                    limits,
                    &body,
                    &Arc::new(headers),
                    &Arc::new(properties),
                    &TestGate::disabled(),
                )
            }
        }
    }

    /// Sync eval for mutating expressions: borrows the exchange containers,
    /// runs the pre-compiled AST under the script's [`BindingPlan`], and
    /// returns the result value plus the validated deltas.
    ///
    /// The plan bounds inbound conversion, scope binding, and the write-back
    /// diff to what the script can reach. The write-back stays a
    /// validate-all-then-commit transaction (task 2.3, B2 + B3): pre-eval native
    /// snapshots are compared with the post-eval scope values through
    /// [`rhai_values_differ`] (type-sensitive), and only added/changed/removed
    /// entries are converted (generic targets) and validated. A stream body
    /// binds as the access-aware marker, and the post-eval rule (task 2.2)
    /// refuses a materialized stream without a forgiving guard hit; a
    /// still-marker body is unassigned without clone or count.
    ///
    /// Ownership protocol: the caller-side guard owns the original JSON maps
    /// behind `Arc`s; this function clones only HANDLES, never recovers the
    /// maps. The pre-eval rhai map of a `Full`/`Pruned` container is held as an
    /// `Arc<rhai::Map>` borrowed by both the reader view and the diff, and the
    /// scope is seeded through exactly one [`Self::working_copy`] per bound
    /// container. The caller applies the returned validated deltas onto its
    /// recovered originals — infallibly, since insert/remove only touch
    /// validated `serde_json` values.
    ///
    /// Per-container application:
    /// - `Skip`: no conversion, no scope binding, no post-eval borrow, no diff;
    ///   no deltas are returned and the caller keeps the original map.
    /// - `Pruned(keys)`: only `keys` are converted, bound, and compared; the
    ///   validated deltas are returned for the caller to apply onto the
    ///   original map. A pruned key the pre map did not hold cannot appear
    ///   post-eval (writes force `Full` by construction); if it does, the
    ///   defensive arm refuses payload-blind.
    /// - `Full`: the previous eager path, unchanged.
    ///
    /// `may_mutate` gates the compare: a bound container whose flag is `false`
    /// borrows no scope map and runs no diff. The flag is the strict proof from
    /// [`BindingPlan::compute`] (no binder, write, method call, call argument,
    /// iteration source, or `is_def_var` touching the container); the compare
    /// runs whenever the walk cannot rule those out.
    fn eval_mut_sync(
        ast: &rhai::AST,
        plan: &BindingPlan,
        limits: &RhaiLimitsConfig,
        body: &Body,
        headers: &Arc<HashMap<String, Value>>,
        properties: &Arc<HashMap<String, Value>>,
        gate: &TestGate,
    ) -> EvalMutResult {
        // 0. The caller-owned JSON maps are the single shared pre-run
        //    representation; clone handles only, never deep-copy the maps.
        let headers_json = Arc::clone(headers);
        let properties_json = Arc::clone(properties);

        // 1. Pre-eval native maps, HEADERS then PROPERTIES (today's inbound
        //    order); a skipped container is not converted at all.
        let pre_headers = Self::pre_container_map(&headers_json, &plan.headers, "header entry")?;
        let pre_properties =
            Self::pre_container_map(&properties_json, &plan.properties, "property entry")?;

        // 2. Body next. A skipped body is never bound: no marker, no counters,
        //    no pre-eval clone — the script cannot touch it. A stream marker
        //    must not be cloned for snapshotting (a clone counts as a read and
        //    would wrongly trip the refusal rule); eager bodies are cloned once
        //    so the post-eval comparison can detect an assignment. The clone is
        //    skipped when `may_mutate` rules the compare out: `body_change` is
        //    its only consumer.
        let body_bound = !matches!(plan.body, ContainerPlan::Skip);
        let (body_dyn, stream) = if body_bound {
            let (value, counters) = Self::bind_body(body)?;
            (Some(value), counters)
        } else {
            (None, None)
        };
        let pre_body = match (&body_dyn, &stream) {
            (Some(value), None) if plan.may_mutate.get(Container::Body) => Some(value.clone()),
            _ => None,
        };

        // 3. Reader views for EVERY container. A skipped container keeps an
        //    empty materialised map plus the real JSON map, so its value
        //    readers answer from the retained on-demand fallback and its
        //    presence readers from JSON containment.
        let headers_view = Arc::new(ReaderView::new(
            Arc::clone(&headers_json),
            Arc::clone(&pre_headers),
        ));
        let properties_view = Arc::new(ReaderView::new(
            Arc::clone(&properties_json),
            Arc::clone(&pre_properties),
        ));
        let mut engine = RhaiLanguage::create_base_engine(limits);
        RhaiLanguage::register_mutating_readers(
            &mut engine,
            Arc::clone(&headers_view),
            Arc::clone(&properties_view),
        );
        RhaiLanguage::register_test_gate(&mut engine, gate);

        // 4. Scope: one working copy per BOUND container, seeded from the same
        //    snapshot the readers and the diff hold.
        let mut scope = Scope::new();
        if !matches!(plan.headers, ContainerPlan::Skip) {
            scope.push("headers", Self::working_copy(&pre_headers));
        }
        if !matches!(plan.properties, ContainerPlan::Skip) {
            scope.push("properties", Self::working_copy(&pre_properties));
        }
        if let Some(body_dyn) = body_dyn {
            scope.push_dynamic("body", body_dyn);
        }

        let resolved = resolve_rhai_limits(limits);
        let result: rhai::Dynamic = engine
            .eval_ast_with_scope(&mut scope, ast)
            .map_err(|e| eval_error(&e, "value", &resolved))?;

        // POST-EVAL RULE: an unforgiven stream materialization refuses before
        // any write-back — no partial mutation. A skipped body bound no marker,
        // so it cannot have been read.
        if let Some(counters) = &stream {
            counters.refuse_if_unforgiven("value")?;
        }

        // 5. Post-eval maps. Both BOUND scope map types are validated before
        // either diff (task 2.3 parity). A `Skip` container or a compare gated
        // off by `may_mutate` borrows nothing. A whole-variable reassignment to
        // a non-map is a typed boundary violation, never a silent fallback.
        let post_headers = Self::post_container_map(
            &scope,
            &plan.headers,
            plan.may_mutate.get(Container::Headers),
            "headers",
        )?;
        let post_properties = Self::post_container_map(
            &scope,
            &plan.properties,
            plan.may_mutate.get(Container::Properties),
            "properties",
        )?;

        // 6. Validate every pending change BEFORE committing any of it —
        // generic entry targets only, runtime keys never enter diagnostics.
        let header_deltas = match &post_headers {
            Some(post) => Some(Self::container_deltas(
                &pre_headers,
                post,
                &plan.headers,
                "headers",
                "header entry",
            )?),
            None => None,
        };
        let property_deltas = match &post_properties {
            Some(post) => Some(Self::container_deltas(
                &pre_properties,
                post,
                &plan.properties,
                "properties",
                "property entry",
            )?),
            None => None,
        };
        let body_change = if body_bound && plan.may_mutate.get(Container::Body) {
            Self::body_change(&scope, pre_body.as_ref(), stream.as_ref())?
        } else {
            None
        };
        let result_value = dynamic_to_value(result, "value")?;

        // 7. Drop the engine (which owns the reader closures) and the local
        //    view handles. The caller-side guard keeps the originals; this
        //    function never recovers them — it only releases its handles.
        drop(engine);
        drop(headers_view);
        drop(properties_view);

        // 8. Return the validated deltas; the caller applies them onto its
        //    recovered originals (insert/remove on validated values only).
        Ok((result_value, header_deltas, property_deltas, body_change))
    }

    /// Build the pre-eval rhai map a container plan binds.
    ///
    /// `Skip` produces the empty map (the reader view's materialised side; the
    /// JSON map still answers on-demand), `Pruned` converts exactly the literal
    /// keys present in the JSON map, and `Full` converts every entry. Conversion
    /// labels stay generic; runtime keys never enter diagnostics.
    fn pre_container_map(
        json: &HashMap<String, Value>,
        plan: &ContainerPlan,
        target: &str,
    ) -> Result<Arc<rhai::Map>, LanguageError> {
        let mut map = rhai::Map::new();
        match plan {
            ContainerPlan::Skip => {}
            ContainerPlan::Pruned(keys) => {
                for key in keys {
                    if let Some(value) = json.get(key) {
                        map.insert(key.clone().into(), json_to_dynamic(value, target)?);
                    }
                }
            }
            ContainerPlan::Full => {
                for (key, value) in json {
                    map.insert(key.clone().into(), json_to_dynamic(value, target)?);
                }
            }
        }
        Ok(Arc::new(map))
    }

    /// Borrow the post-eval scope map for a container whose compare will run.
    ///
    /// Returns `None` for a `Skip` container (never bound) and for a bound
    /// container whose `may_mutate` flag is `false` (Task 2.1). Both borrows in
    /// [`Self::eval_mut_sync`] happen before either diff.
    fn post_container_map<'a>(
        scope: &'a Scope<'_>,
        plan: &ContainerPlan,
        may_mutate: bool,
        container: &'static str,
    ) -> Result<Option<rhai::DynamicReadLock<'a, rhai::Map>>, LanguageError> {
        if matches!(plan, ContainerPlan::Skip) || !may_mutate {
            return Ok(None);
        }
        Self::scope_map(scope, container).map(Some)
    }

    /// Compute the deltas for one bound container.
    ///
    /// A pruned scope map can never gain a key (writes force `Full` by
    /// construction), so an unexpected post-eval key is a defensive
    /// payload-blind [`LanguageError::ConversionError`] naming only the
    /// container, never the key.
    fn container_deltas(
        pre: &rhai::Map,
        post: &rhai::Map,
        plan: &ContainerPlan,
        container: &'static str,
        target: &str,
    ) -> Result<Vec<(String, EntryDelta)>, LanguageError> {
        if matches!(plan, ContainerPlan::Pruned(_)) && post.keys().any(|key| !pre.contains_key(key))
        {
            return Err(LanguageError::ConversionError {
                source_type: "unexpected key".to_string(),
                target: container.to_string(),
            });
        }
        map_deltas(pre, post, target)
    }

    /// Classify the post-eval `body` as assigned (converted) or unassigned.
    ///
    /// A streaming body that is still the marker is unassigned by definition;
    /// the check borrows the marker without cloning it. An eager body is
    /// compared with its pre-eval snapshot through [`rhai_values_differ`].
    fn body_change(
        scope: &Scope<'_>,
        pre_body: Option<&rhai::Dynamic>,
        stream: Option<&StreamCounters>,
    ) -> Result<Option<Body>, LanguageError> {
        let Some(post) = scope.get("body") else {
            return Ok(None);
        };
        if stream.is_some() {
            // Still-marker => unassigned (comparison marker==marker).
            if post.read_lock::<StreamBodyRef>().is_some() {
                return Ok(None);
            }
            return Ok(Some(value_to_body(dynamic_to_value(post.clone(), "body")?)));
        }
        match pre_body {
            Some(pre_body) if rhai_values_differ(pre_body, post) => {
                Ok(Some(value_to_body(dynamic_to_value(post.clone(), "body")?)))
            }
            _ => Ok(None),
        }
    }

    /// Borrow the post-eval `headers`/`properties` scope value as a map.
    ///
    /// A whole-variable reassignment to a non-map is a typed boundary
    /// violation, not a silent no-op: falling back to the pre-eval snapshot
    /// would discard every mutation the script made to that container before
    /// the invalid assignment while still committing unrelated changes.
    /// Borrows through a read lock (no clone, so a container holding a stream
    /// marker is not counted as a read) and refuses a wrong type with a
    /// payload-blind [`LanguageError::ConversionError`] naming the generic
    /// container — never a runtime key or value.
    fn scope_map<'a>(
        scope: &'a Scope<'_>,
        container: &'static str,
    ) -> Result<rhai::DynamicReadLock<'a, rhai::Map>, LanguageError> {
        let value = scope
            .get(container)
            .ok_or_else(|| LanguageError::ConversionError {
                source_type: "missing".to_string(),
                target: container.to_string(),
            })?;
        value
            .read_lock::<rhai::Map>()
            .ok_or_else(|| LanguageError::ConversionError {
                source_type: value.type_name().to_string(),
                target: container.to_string(),
            })
    }
}

struct RhaiExpression {
    ast: Arc<AST>,
    limits: RhaiLimitsConfig,
}

struct RhaiPredicate {
    ast: Arc<AST>,
    limits: RhaiLimitsConfig,
}

/// A group of read-only Rhai predicates evaluated together in declaration
/// order.
///
/// One engine and one exchange snapshot are built per [`first_match`] call;
/// every clause reuses them with a fresh [`Scope`]. Each clause keeps its own
/// timeout and operation budget, so budgets never accumulate across clauses.
///
/// [`first_match`]: PredicateGroup::first_match
pub struct RhaiPredicateGroup {
    asts: Vec<Arc<AST>>,
    limits: RhaiLimitsConfig,
    /// Test-only: number of real body conversions performed by this instance.
    /// Incremented inside [`RhaiPredicateGroup::counted_body_to_dynamic`], so
    /// it tracks work rather than a manual call-site marker: one per
    /// `first_match` call for eager bodies, one per clause for stream bodies.
    #[cfg(test)]
    snapshot_conversions: AtomicUsize,
    /// Test-only: clause indices evaluated, in evaluation order.
    #[cfg(test)]
    eval_log: Arc<Mutex<Vec<usize>>>,
}

impl RhaiPredicateGroup {
    /// Convert a body for clause evaluation, counting the conversion in test
    /// builds. Both conversion sites in [`first_match`] route through here, so
    /// the test counter tracks real conversions instead of a manual marker: an
    /// eager-body regression that re-converts per clause is observable, and
    /// the stream branch's legitimate per-clause conversions are counted too.
    /// In non-test builds the increment is compiled out and this inlines to
    /// [`RhaiLanguage::body_to_dynamic`].
    #[inline]
    fn counted_body_to_dynamic(
        &self,
        body: &Body,
        target: &str,
    ) -> Result<rhai::Dynamic, LanguageError> {
        #[cfg(test)]
        self.snapshot_conversions.fetch_add(1, Ordering::Relaxed);
        RhaiLanguage::body_to_dynamic(body, target)
    }
}

#[cfg(test)]
impl RhaiPredicateGroup {
    /// Number of body snapshot conversions performed by this instance.
    pub(crate) fn snapshot_conversions(&self) -> usize {
        self.snapshot_conversions.load(Ordering::Relaxed)
    }

    /// Clause indices evaluated by this instance, in evaluation order.
    pub(crate) fn eval_log(&self) -> Vec<usize> {
        self.eval_log
            .lock()
            .expect("eval_log mutex poisoned")
            .clone()
    }
}

/// Strict predicate result: predicates must evaluate to a real boolean. No
/// truthiness coercion — any other value (including Null) is a type error
/// (change `language-value-boundary`). Shared by [`RhaiPredicate`] and
/// [`RhaiPredicateGroup`] so both report the identical error class.
fn strict_predicate_bool(val: &Value) -> Result<bool, LanguageError> {
    match val {
        Value::Bool(b) => Ok(*b),
        other => Err(LanguageError::TypeMismatch {
            expected: "bool".to_string(),
            actual: value_type_name(other).to_string(),
            position: None,
        }),
    }
}

/// Shared async eval helper used by both [`RhaiExpression`] and [`RhaiPredicate`].
/// Resolves limits, applies the timeout, and runs the script via `spawn_blocking`.
async fn eval_async(
    ast: Arc<AST>,
    limits: &RhaiLimitsConfig,
    exchange: &Exchange,
) -> Result<Value, LanguageError> {
    let r = resolve_rhai_limits(limits);
    let timeout = Duration::from_millis(r.execution_timeout_ms);
    // Exactly one body conversion: the snapshot owns the converted body plus
    // the header/property maps.
    let snapshot = RhaiLanguage::snapshot(exchange)?;
    let limits = limits.clone();

    tokio::time::timeout(timeout, async move {
        tokio::task::spawn_blocking(move || {
            RhaiLanguage::eval_sync(
                &ast,
                &limits,
                snapshot.body,
                snapshot.headers,
                snapshot.properties,
            )
        })
        .await
        .map_err(|_join| {
            // Panic payload may carry exchange data — never render it.
            LanguageError::EvalFailure {
                class: ExpressionErrorClass::Runtime,
                position: None,
                detail: None,
            }
        })?
    })
    .await
    .map_err(|_elapsed| LanguageError::EvalFailure {
        class: ExpressionErrorClass::Timeout,
        position: None,
        detail: Some(format!(
            "execution-timeout {}ms exceeded",
            r.execution_timeout_ms
        )),
    })?
}

#[async_trait]
impl Expression for RhaiExpression {
    async fn evaluate(&self, exchange: &Exchange) -> Result<Value, LanguageError> {
        eval_async(self.ast.clone(), &self.limits, exchange).await
    }
}

#[async_trait]
impl Predicate for RhaiPredicate {
    async fn matches(&self, exchange: &Exchange) -> Result<bool, LanguageError> {
        let val = eval_async(self.ast.clone(), &self.limits, exchange).await?;
        // Strict bool: no truthiness coercion, identical class to the group path.
        strict_predicate_bool(&val)
    }
}

#[async_trait]
impl PredicateGroup for RhaiPredicateGroup {
    async fn first_match(
        &self,
        exchange: &Exchange,
    ) -> Result<Option<usize>, IndexedPredicateError> {
        let r = resolve_rhai_limits(&self.limits);
        let timeout = Duration::from_millis(r.execution_timeout_ms);

        // Snapshot ONCE, before the clause loop: header/property maps always,
        // the body only for eager bodies. A stream-body marker is converted
        // per clause instead — cloning a marker counts as a materializing read,
        // so sharing one marker across clauses would corrupt the per-clause
        // refusal accounting.
        let stream_body = matches!(&exchange.input.body, Body::Stream(_));
        let (shared_body, headers_map, properties_map) = if stream_body {
            let (headers, properties) = RhaiLanguage::snapshot_maps(exchange)
                .map_err(|error| IndexedPredicateError { index: 0, error })?;
            (None, headers, properties)
        } else {
            // Body first, then the maps: preserves `snapshot`'s error
            // precedence (body -> header entry -> property entry).
            let body = self
                .counted_body_to_dynamic(&exchange.input.body, "body")
                .map_err(|error| IndexedPredicateError { index: 0, error })?;
            let (headers, properties) = RhaiLanguage::snapshot_maps(exchange)
                .map_err(|error| IndexedPredicateError { index: 0, error })?;
            (Some(body), headers, properties)
        };

        // ONE eval engine for the whole call, built before the loop from the
        // shared `Arc` snapshots. The clause loop only clones the `Arc`s — the
        // per-clause scope working copies are created inside `eval_with_engine`.
        let headers_map = Arc::new(headers_map);
        let properties_map = Arc::new(properties_map);
        let engine = Arc::new(RhaiLanguage::create_eval_engine(
            &self.limits,
            Arc::clone(&headers_map),
            Arc::clone(&properties_map),
        ));

        for (index, ast) in self.asts.iter().enumerate() {
            #[cfg(test)]
            self.eval_log
                .lock()
                .expect("eval_log mutex poisoned")
                .push(index);

            // Eager bodies reuse the shared conversion; stream bodies get a
            // fresh marker per clause (exempt from the once-only rule).
            let body = match &shared_body {
                Some(body) => body.clone(),
                None => self
                    .counted_body_to_dynamic(&exchange.input.body, "body")
                    .map_err(|error| IndexedPredicateError { index, error })?,
            };

            let engine = Arc::clone(&engine);
            let ast = Arc::clone(ast);
            let headers = Arc::clone(&headers_map);
            let properties = Arc::clone(&properties_map);

            // Per-clause timeout + `spawn_blocking`, mirroring `eval_async`.
            // rhai's `eval_ast_with_scope` takes `&self`, so the one engine is
            // shared by cloning the `Arc` into each blocking task.
            let clause_result = tokio::time::timeout(timeout, async move {
                tokio::task::spawn_blocking(move || {
                    RhaiLanguage::eval_with_engine(&engine, &ast, body, headers, properties, &r)
                })
                .await
                .map_err(|_join| {
                    // Panic payload may carry exchange data — never render it.
                    LanguageError::EvalFailure {
                        class: ExpressionErrorClass::Runtime,
                        position: None,
                        detail: None,
                    }
                })?
            })
            .await
            .map_err(|_elapsed| IndexedPredicateError {
                index,
                error: LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Timeout,
                    position: None,
                    detail: Some(format!(
                        "execution-timeout {}ms exceeded",
                        r.execution_timeout_ms
                    )),
                },
            })?
            .map_err(|error| IndexedPredicateError { index, error })?;

            match strict_predicate_bool(&clause_result) {
                Ok(true) => return Ok(Some(index)),
                Ok(false) => {}
                Err(error) => return Err(IndexedPredicateError { index, error }),
            }
        }

        Ok(None)
    }
}

/// One-shot test gate shared between a test and the blocking eval worker.
///
/// The worker runs on a different thread, so caller-thread TLS cannot reach
/// it; the channels travel inside the expression instead.
pub(crate) struct GateChannels {
    /// Set by the worker once the script reaches `__eval_gate()`.
    entered: Arc<AtomicBool>,
    /// Bounded release channel; dropped by the test on unwind.
    release_rx: std::sync::mpsc::Receiver<()>,
}

/// Test-only gate slot owned by a [`RhaiMutatingExpression`].
///
/// The type compiles in EVERY build so `evaluate` needs no `cfg`; production
/// always passes `TestGate::disabled()` — an empty slot — costing one `Arc`
/// clone plus one `Option` check per evaluation. Channels are installed only
/// through the `#[cfg(test)]` constructor, and `__eval_gate()` is registered
/// on the mutating engine only when the slot is occupied.
#[derive(Clone, Default)]
pub(crate) struct TestGate(Arc<Mutex<Option<GateChannels>>>);

impl TestGate {
    /// An empty slot: no channels, so `__eval_gate()` is never registered.
    fn disabled() -> TestGate {
        TestGate::default()
    }

    /// Install live channels into a fresh slot so the next evaluation
    /// registers `__eval_gate()`/`__test_panic()` and the worker can be
    /// parked mid-script.
    #[cfg(test)]
    fn install(channels: GateChannels) -> TestGate {
        TestGate(Arc::new(Mutex::new(Some(channels))))
    }
}

/// Test-only handle to a parked eval worker.
///
/// `entered` is set by the worker inside `__eval_gate()`; `release_tx`
/// unblocks it. Dropping the sender is also a release: the worker's
/// `Disconnected` arm completes cleanly.
#[cfg(test)]
pub(crate) struct GateHandle {
    entered: Arc<AtomicBool>,
    release_tx: std::sync::mpsc::Sender<()>,
}

/// Recover the owned value from an `Arc`, counting a fallback clone when a
/// late `Arc` handle (the dispatch worker) is still alive.
///
/// THE sole fallback site: zero on a clean handoff, one per container while
/// the dispatch worker provably still holds the handle. The increment lives
/// here so a test can pin the ownership mechanism.
fn unwrap_or_clone_arc<T: Clone>(arc: Arc<T>) -> T {
    match Arc::try_unwrap(arc) {
        Ok(owned) => owned,
        Err(arc) => {
            #[cfg(test)]
            crate::transaction::GUARD_FALLBACK_CLONES.with(|c| c.set(c.get() + 1));
            (*arc).clone()
        }
    }
}

/// Apply validated entry deltas onto a recovered container.
///
/// PANIC-FREE BY CONSTRUCTION: every delta value is a validated
/// `serde_json` value produced by the outbound converter, and this only does
/// `HashMap` insert / remove — no user code, no indexing.
fn apply_entry_deltas(map: &mut HashMap<String, Value>, deltas: Option<Vec<(String, EntryDelta)>>) {
    if let Some(deltas) = deltas {
        for (key, delta) in deltas {
            match delta {
                EntryDelta::Set(value) => {
                    map.insert(key, value);
                }
                EntryDelta::Remove => {
                    map.remove(&key);
                }
            }
        }
    }
}

/// Owns the exchange's `headers`/`properties`/`body` originals across a
/// mutating dispatch and restores them on EVERY exit path.
///
/// `take` replaces each field with its `Default` placeholder and keeps the
/// original behind an `Arc`; the dispatch closure receives only `Arc` clones.
/// `commit` applies the validated deltas to the recovered originals; `Drop`
/// moves the untouched originals back. The guard is therefore structurally
/// unable to lose a container: success, eval error, panic, timeout and future
/// drop all converge on either the fully applied deltas or the as-of-dispatch
/// state.
struct MutatingEvalGuard<'a> {
    exchange: &'a mut Exchange,
    headers: Option<Arc<HashMap<String, Value>>>,
    properties: Option<Arc<HashMap<String, Value>>>,
    body: Option<Arc<Body>>,
}

impl<'a> MutatingEvalGuard<'a> {
    /// Detach the exchange containers for the dispatch, leaving defaults.
    fn take(exchange: &'a mut Exchange) -> Self {
        let headers = Arc::new(std::mem::take(&mut exchange.input.headers));
        let properties = Arc::new(std::mem::take(&mut exchange.properties));
        let body = Arc::new(std::mem::take(&mut exchange.input.body));
        Self {
            exchange,
            headers: Some(headers),
            properties: Some(properties),
            body: Some(body),
        }
    }

    /// Apply the validated deltas and hand the containers back to the exchange.
    ///
    /// Destructor-panic ordering (design.md, overriding the 667 branch). A
    /// `Body` value can carry a custom owner in ANY variant (`Stream`'s boxed
    /// user stream, `Bytes`' custom owner), so its teardown can run foreign
    /// code. When the script assigned a body, recover/apply/assign headers,
    /// then properties, then assign the replacement body (dropping the
    /// `Default` placeholder — trivial), and drop the ORIGINAL body `Arc`
    /// LAST via `take`-then-`drop`: `take` clears the field first, so the
    /// teardown runs with the guard already holding `None` and a panicking
    /// destructor cannot re-enter it. Assigning `None` to the field instead is
    /// drop-then-write: a panic mid-drop leaves a zombie `Some(Arc<Body>)`
    /// whose strong count is already 0, and the guard's `Drop` would then fail
    /// `try_unwrap` and clone partially destroyed data over the committed NEW
    /// body. A panicking destructor of any variant therefore leaves the
    /// complete NEW state on all three containers, never a mix. When the body
    /// is unassigned, move the original back FIRST (`try_unwrap` is a move —
    /// no destructor runs; a clone-fallback's leftover `Arc` drop would panic
    /// after the assignment, leaving complete as-of-dispatch state), then
    /// headers, then properties.
    ///
    /// The applier is panic-free: only `HashMap` insert/remove on validated
    /// `serde_json` values, so a recovered container local cannot be dropped
    /// before it is assigned back.
    fn commit(
        &mut self,
        header_deltas: Option<Vec<(String, EntryDelta)>>,
        property_deltas: Option<Vec<(String, EntryDelta)>>,
        body_change: Option<Body>,
    ) {
        if body_change.is_none() {
            // Unassigned body: restore the original FIRST.
            if let Some(arc) = self.body.take() {
                self.exchange.input.body = unwrap_or_clone_arc(arc);
            }
        }

        let mut owned_headers = unwrap_or_clone_arc(
            self.headers
                .take()
                .expect("guard owns headers until commit"), // allow-unwrap
        );
        apply_entry_deltas(&mut owned_headers, header_deltas);
        self.exchange.input.headers = owned_headers;

        let mut owned_properties = unwrap_or_clone_arc(
            self.properties
                .take()
                .expect("guard owns properties until commit"), // allow-unwrap
        );
        apply_entry_deltas(&mut owned_properties, property_deltas);
        self.exchange.properties = owned_properties;

        if let Some(body) = body_change {
            // Assigned body: assign the replacement (drops the trivial
            // `Default` placeholder), then clear the slot BEFORE dropping the
            // ORIGINAL body `Arc` LAST. `take` completes first, so a
            // panicking destructor cannot leave a zombie `Some` for `Drop`.
            self.exchange.input.body = body;
            drop(self.body.take());
        }
    }
}

impl Drop for MutatingEvalGuard<'_> {
    fn drop(&mut self) {
        // Any container not committed here is an uncommitted original: move it
        // back as-of-dispatch (a counted clone only while the dispatch worker
        // still holds its `Arc` handle). Headers, then properties, then body
        // LAST, so a panic in the body fallback's leftover-`Arc` drop happens
        // after the body assignment and leaves complete as-of-dispatch state.
        if let Some(arc) = self.headers.take() {
            self.exchange.input.headers = unwrap_or_clone_arc(arc);
        }
        if let Some(arc) = self.properties.take() {
            self.exchange.properties = unwrap_or_clone_arc(arc);
        }
        if let Some(arc) = self.body.take() {
            self.exchange.input.body = unwrap_or_clone_arc(arc);
        }
    }
}

/// A Rhai script expression that can mutate the Exchange during evaluation.
///
/// The script has access to three mutable scope variables:
/// - `headers` — a Rhai map (`#{}`) representing the exchange headers
/// - `properties` — a Rhai map (`#{}`) representing the exchange properties
/// - `body` — the exchange body, natively typed (a streaming body binds as
///   a refusal marker; assigning a value replaces it)
///
/// Changes to these variables are propagated back to the Exchange after evaluation.
/// If evaluation fails, all changes are **rolled back atomically**.
///
/// # Note on API differences
///
/// This engine provides the `header()` and `property()` readers, backed by the
/// pre-run snapshot of the exchange maps. A reader therefore returns the
/// pre-run value even after the script mutates the corresponding map: after
/// `headers["k"] = "new"`, `header("k")` still returns the pre-run value while
/// the mutated map is what propagates back to the exchange. `set_header()` and
/// `set_property()` are NOT provided; use direct map assignment syntax instead:
///
/// ```rhai
/// headers["tenant"] = "acme";       // set header
/// properties["trace"] = "enabled";  // set property
/// body = "new content";             // set body
/// let v = header("existing");       // read header (pre-run snapshot)
/// let p = property("trace");        // read property (pre-run snapshot)
/// ```
///
/// # Leaked futures
///
/// If an in-flight evaluating future is leaked — after evaluation has begun
/// and the exchange containers are in the dispatch guard's custody
/// (`mem::forget`, `Box::leak`, `ManuallyDrop`, a leaked task) — its `Drop`
/// never runs: the exchange is left permanently holding default placeholders
/// (empty headers, empty properties, `Body::Empty`) and the original
/// containers are leaked with it. Callers that await or drop the future are
/// unaffected, and while the future is alive the placeholders are
/// unobservable through the exclusive borrow. Unlike the clone-based
/// handoff this replaces — which kept the exchange intact in this case —
/// the containers are not restored and cannot be recovered.
struct RhaiMutatingExpression {
    ast: Arc<AST>,
    plan: BindingPlan,
    limits: RhaiLimitsConfig,
    /// Test-only eval gate; `TestGate::disabled()` in every production build.
    gate: TestGate,
}

#[async_trait]
impl MutatingExpression for RhaiMutatingExpression {
    async fn evaluate(&self, exchange: &mut Exchange) -> Result<Value, LanguageError> {
        let r = resolve_rhai_limits(&self.limits);
        let timeout = Duration::from_millis(r.execution_timeout_ms);

        // The guard owns the originals for the whole dispatch: the exchange
        // holds `Default` placeholders until `commit` (success) or `Drop`
        // (every other exit path) moves them back. No map/body data is cloned
        // — only `Arc` handles plus the cached AST/plan/limits.
        let mut guard = MutatingEvalGuard::take(exchange);
        let ast = self.ast.clone();
        let plan = self.plan.clone();
        let limits = self.limits.clone();
        let gate = self.gate.clone();

        // Guard invariant: `take` keeps all three slots occupied until
        // `commit`/`Drop`; the expects below are the unreachable-else form of
        // that invariant, marked for lint-unwrap.
        let body = Arc::clone(
            guard
                .body
                .as_ref()
                .expect("guard owns the containers through dispatch"), // allow-unwrap
        );
        let headers = Arc::clone(
            guard
                .headers
                .as_ref()
                .expect("guard owns the containers through dispatch"), // allow-unwrap
        );
        let properties = Arc::clone(
            guard
                .properties
                .as_ref()
                .expect("guard owns the containers through dispatch"), // allow-unwrap
        );

        let join = tokio::task::spawn_blocking(move || {
            RhaiLanguage::eval_mut_sync(&ast, &plan, &limits, &body, &headers, &properties, &gate)
        });

        // Timeout boundary (design.md deviation): the deadline covers worker
        // eval + validation only; delta application runs on this async side
        // immediately after the join resolves.
        // spawn_blocking gives Result<Result<..., JoinErr>, timeout gives Result<Result<..., JoinErr>, Elapsed>
        match tokio::time::timeout(timeout, join).await {
            Ok(Ok(Ok((value, header_deltas, property_deltas, body_change)))) => {
                // Commit the validated deltas; only an assigned body is
                // replaced, so a header-only script leaves the body
                // bit-identical.
                guard.commit(header_deltas, property_deltas, body_change);
                Ok(value)
            }
            Ok(Ok(Err(e))) => {
                // Eval error — the guard's `Drop` restores as-of-dispatch.
                Err(e)
            }
            Ok(Err(_join_err)) => {
                // Panic payload may carry exchange data — never render it.
                Err(LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Runtime,
                    position: None,
                    detail: None,
                })
            }
            Err(_elapsed) => {
                // Timeout — the guard's `Drop` restores as-of-dispatch.
                Err(LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Timeout,
                    position: None,
                    detail: Some(format!(
                        "execution-timeout {}ms exceeded",
                        r.execution_timeout_ms
                    )),
                })
            }
        }
    }
}

impl Language for RhaiLanguage {
    fn name(&self) -> &'static str {
        "rhai"
    }

    fn create_expression(&self, script: &str) -> Result<Box<dyn Expression>, LanguageError> {
        // Two-AST discipline: walk-AST (None) enforces read-only purity,
        // exec-AST (Simple) is cached for evaluation. Parse errors surface
        // here at route construction rather than first message.
        let ast = Self::compile_read_only(script, &self.limits)?;
        debug!("rhai expression compiled");
        Ok(Box::new(RhaiExpression {
            ast: Arc::new(ast),
            limits: self.limits.clone(),
        }))
    }

    fn create_predicate(&self, script: &str) -> Result<Box<dyn Predicate>, LanguageError> {
        let ast = Self::compile_read_only(script, &self.limits)?;
        debug!("rhai expression compiled");
        Ok(Box::new(RhaiPredicate {
            ast: Arc::new(ast),
            limits: self.limits.clone(),
        }))
    }

    /// Compile each clause through the same read-only path as
    /// [`Self::create_predicate`]. An empty slice returns `Ok(None)` so
    /// zero-clause callers fall back to sequential evaluation.
    fn create_predicate_group(
        &self,
        scripts: &[&str],
    ) -> Result<Option<Box<dyn PredicateGroup>>, LanguageError> {
        if scripts.is_empty() {
            return Ok(None);
        }

        let mut asts = Vec::with_capacity(scripts.len());
        for script in scripts {
            asts.push(Arc::new(Self::compile_read_only(script, &self.limits)?));
        }

        debug!("rhai predicate group compiled");
        Ok(Some(Box::new(RhaiPredicateGroup {
            asts,
            limits: self.limits.clone(),
            #[cfg(test)]
            snapshot_conversions: AtomicUsize::new(0),
            #[cfg(test)]
            eval_log: Arc::new(Mutex::new(Vec::new())),
        })))
    }

    /// Create a mutating Rhai expression.
    ///
    /// The script can modify `headers`, `properties`, and `body` via assignment syntax.
    /// See `RhaiMutatingExpression` for full documentation.
    fn create_mutating_expression(
        &self,
        script: &str,
    ) -> Result<Box<dyn MutatingExpression>, LanguageError> {
        let engine = Self::create_base_engine(&self.limits);
        let ast = engine.compile(script).map_err(|e| {
            debug!(error = %e, "rhai expression compile failed");
            compile_error_to_parse_error(&e, script, &self.limits)
        })?;
        #[cfg(test)]
        COMPILE_COUNT.with(|c| c.set(c.get() + 1));
        // The binding decision is computed once from the cached exec AST: the
        // same AST the evaluation runs, so the plan describes exactly the
        // surfaces that execute.
        let plan = BindingPlan::compute(&ast);
        debug!("rhai expression compiled");
        Ok(Box::new(RhaiMutatingExpression {
            ast: Arc::new(ast),
            plan,
            limits: self.limits.clone(),
            gate: TestGate::disabled(),
        }))
    }
}

/// Test-only twin of [`Language::create_mutating_expression`] that installs a
/// live [`TestGate`] in the returned expression.
///
/// Construction mirrors the production path exactly (base engine, one compile,
/// plan computed from the exec AST) so the gated expression differs only in
/// its `gate` field. The returned [`GateHandle`] lets a test observe when the
/// worker parks in `__eval_gate()` and release it afterwards.
#[cfg(test)]
impl RhaiLanguage {
    fn create_mutating_expression_with_test_gate(
        &self,
        script: &str,
    ) -> Result<(Box<dyn MutatingExpression>, GateHandle), LanguageError> {
        let engine = Self::create_base_engine(&self.limits);
        let ast = engine.compile(script).map_err(|e| {
            debug!(error = %e, "rhai expression compile failed");
            compile_error_to_parse_error(&e, script, &self.limits)
        })?;
        COMPILE_COUNT.with(|c| c.set(c.get() + 1));
        let plan = BindingPlan::compute(&ast);

        let entered = Arc::new(AtomicBool::new(false));
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let gate = TestGate::install(GateChannels {
            entered: Arc::clone(&entered),
            release_rx,
        });

        debug!("rhai expression compiled");
        Ok((
            Box::new(RhaiMutatingExpression {
                ast: Arc::new(ast),
                plan,
                limits: self.limits.clone(),
                gate,
            }),
            GateHandle {
                entered,
                release_tx,
            },
        ))
    }
}

impl Default for RhaiLanguage {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use camel_api::{ErrorPosition, ExpressionErrorClass};
    use camel_language_api::{
        EvalMeta, Exchange, Language, LanguageError, Message, PredicateGroup, RhaiLimitsConfig,
        Value, to_expression_failed,
    };
    use std::collections::HashMap;
    use std::fs;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use tempfile::NamedTempFile;

    use super::{
        RhaiExpression, RhaiLanguage, RhaiMutatingExpression, RhaiPredicate, RhaiPredicateGroup,
        binding_plan::{BindingPlan, ContainerFlags, ContainerPlan},
        snapshot_working_copies,
    };

    #[test]
    fn types_are_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<RhaiExpression>();
        assert_send_sync::<RhaiPredicate>();
        assert_send_sync::<RhaiMutatingExpression>();
    }

    fn exchange_with_header(key: &str, val: &str) -> Exchange {
        let mut msg = Message::default();
        msg.set_header(key, Value::String(val.to_string()));
        Exchange::new(msg)
    }

    fn exchange_with_body(body: &str) -> Exchange {
        Exchange::new(Message::new(body))
    }

    #[tokio::test]
    async fn test_rhai_predicate_simple() {
        let lang = RhaiLanguage::new();
        let pred = lang
            .create_predicate(r#"header("type") == "order""#)
            .unwrap();
        let ex = exchange_with_header("type", "order");
        assert!(pred.matches(&ex).await.unwrap());
    }

    #[tokio::test]
    async fn test_rhai_predicate_false() {
        let lang = RhaiLanguage::new();
        let pred = lang
            .create_predicate(r#"header("type") == "order""#)
            .unwrap();
        let ex = exchange_with_header("type", "invoice");
        assert!(!pred.matches(&ex).await.unwrap());
    }

    #[tokio::test]
    async fn test_rhai_expression_body() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("body").unwrap();
        let ex = exchange_with_body("hello");
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::String("hello".to_string()));
    }

    #[tokio::test]
    async fn test_rhai_expression_concat() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(r#"body + " world""#).unwrap();
        let ex = exchange_with_body("hello");
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::String("hello world".to_string()));
    }

    #[tokio::test]
    async fn test_rhai_property_access() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(r#"property("myProp")"#).unwrap();
        let mut ex = exchange_with_body("test");
        ex.set_property("myProp".to_string(), Value::String("propVal".to_string()));
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::String("propVal".to_string()));
    }

    #[tokio::test]
    async fn test_rhai_missing_header_returns_null() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(r#"header("nonexistent")"#).unwrap();
        let ex = exchange_with_body("test");
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::Null);
    }

    #[tokio::test]
    async fn has_property_separates_absent_and_null_read_only() {
        let lang = RhaiLanguage::new();
        let pred = lang
            .create_predicate(r#"has_property("p") == false && has_property("q") == true"#)
            .expect("predicate compiles");
        let mut ex = exchange_with_body("test");
        ex.set_property("q", Value::Null);
        assert!(pred.matches(&ex).await.expect("predicate evaluates"));
    }

    #[tokio::test]
    async fn has_header_separates_absent_and_null_read_only() {
        let lang = RhaiLanguage::new();
        let present = lang
            .create_expression(r#"has_header("flag")"#)
            .expect("expression compiles");
        let absent = lang
            .create_expression(r#"has_header("nope")"#)
            .expect("expression compiles");

        let mut msg = Message::default();
        msg.set_header("flag", Value::Null);
        let ex = Exchange::new(msg);

        assert_eq!(
            present.evaluate(&ex).await.expect("evaluates"),
            Value::Bool(true)
        );
        assert_eq!(
            absent.evaluate(&ex).await.expect("evaluates"),
            Value::Bool(false)
        );
    }

    #[tokio::test]
    async fn has_header_and_property_work_in_script_step() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["x"] = "1"; has_header("x")"#)
            .expect("mutating script compiles");
        let mut ex = Exchange::new(Message::default());
        let val = expr.evaluate(&mut ex).await.expect("script evaluates");
        assert_eq!(
            val,
            Value::Bool(false),
            "readers are snapshot-backed, so the pre-step absence is reported"
        );
        assert_eq!(ex.input.headers.get("x"), Some(&Value::String("1".into())));

        let both = lang
            .create_mutating_expression(r#"has_header("k") && has_property("p")"#)
            .expect("mutating script compiles");
        let mut msg = Message::default();
        msg.set_header("k", Value::String("v".into()));
        let mut ex = Exchange::new(msg);
        ex.set_property("p", Value::String("v".into()));
        assert_eq!(
            both.evaluate(&mut ex).await.expect("script evaluates"),
            Value::Bool(true)
        );
    }

    #[tokio::test]
    async fn has_header_is_not_a_read_only_mutation() {
        let lang = RhaiLanguage::new();
        lang.create_predicate(r#"has_header("x")"#)
            .expect("presence readers are not read-only mutations");
    }

    /// Reader registration must share the snapshot maps, not copy them: the
    /// callers build each map once and every reader shares it through an
    /// `Arc`. The only deep container copies allowed are the per-evaluation
    /// `working_copy()` scope seeds, which registration must not perform.
    #[test]
    fn snapshot_reader_registration_makes_no_deep_copy() {
        let mut ex = exchange_with_body("payload");
        ex.input
            .headers
            .insert("h".to_string(), Value::String("hv".to_string()));
        ex.properties
            .insert("p".to_string(), Value::String("pv".to_string()));
        let (headers, properties) = RhaiLanguage::snapshot_maps(&ex).expect("small maps convert");
        let headers = Arc::new(headers);
        let properties = Arc::new(properties);

        // Measure the registration alone: the base engine is built before the
        // delta and no scope is created here, so a non-zero delta can only be
        // a deep container copy performed during reader registration.
        let mut engine = RhaiLanguage::create_base_engine(&RhaiLimitsConfig::default());
        let before = snapshot_working_copies();
        RhaiLanguage::register_snapshot_readers(
            &mut engine,
            Arc::clone(&headers),
            Arc::clone(&properties),
        );
        let after = snapshot_working_copies();

        assert_eq!(
            after - before,
            0,
            "reader registration must not deep-copy either snapshot map"
        );
        // Each container backs two closures — one value reader (`header`/
        // `property`) and one presence reader (`has_header`/`has_property`) —
        // and each closure moves its own `Arc` clone. That is 1 caller-held
        // handle + 2 reader-held handles = 3; a hidden `rhai::Map` clone would
        // leave the count unchanged but a copy at the scope seed would not.
        assert_eq!(
            Arc::strong_count(&headers),
            3,
            "header snapshot must be shared by exactly its two readers"
        );
        assert_eq!(
            Arc::strong_count(&properties),
            3,
            "property snapshot must be shared by exactly its two readers"
        );
    }

    #[tokio::test]
    async fn test_rhai_syntax_error() {
        let lang = RhaiLanguage::new();
        let result = lang.create_expression("let x = ;");
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_rhai_runtime_error() {
        // Calling a nonexistent function will produce a runtime error
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(r#"nonexistent_fn()"#).unwrap();
        let ex = exchange_with_body("test");
        let result = expr.evaluate(&ex).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_rhai_function_not_found_has_class_and_position() {
        // Calling a nonexistent function yields a structured FunctionNotFound
        // failure with the engine-reported position.
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("nonexistent_fn()").unwrap();
        let ex = exchange_with_body("test");
        let err = expr.evaluate(&ex).await.unwrap_err();
        match &err {
            LanguageError::EvalFailure {
                class, position, ..
            } => {
                assert!(
                    matches!(class, ExpressionErrorClass::FunctionNotFound),
                    "expected FunctionNotFound, got: {class:?}"
                );
                assert!(position.is_some(), "position must be reported: {err:?}");
            }
            other => panic!("expected EvalFailure, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_rhai_infinite_loop_trips_max_operations() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("loop {}").unwrap();
        let ex = exchange_with_body("test");
        let result = expr.evaluate(&ex).await;
        assert!(result.is_err(), "infinite loop must trip max_operations");
        let msg = format!("{}", result.unwrap_err());
        assert!(
            msg.to_lowercase().contains("operation")
                || msg.to_lowercase().contains("limit")
                || msg.to_lowercase().contains("exceeded"),
            "error should reference the limit: {msg}"
        );
    }

    #[tokio::test]
    async fn test_rhai_oversize_string_trips_max_string_size() {
        let lang = RhaiLanguage::new();
        // Build a string larger than 1 MiB by concat.
        let script =
            "let s = \"\"; loop { s = s + \"aaaaaaaaaa\"; if s.len() > 2000000 { break; } } s";
        let expr = lang.create_expression(script).unwrap();
        let ex = exchange_with_body("test");
        let result = expr.evaluate(&ex).await;
        assert!(result.is_err(), "oversize string must trip limit");
    }

    #[tokio::test]
    async fn test_rhai_oversize_array_trips_max_array_size() {
        let lang = RhaiLanguage::new();
        // Default max_array_size = 10_000; push past it.
        let script = "let a = []; loop { a.push(1); if a.len() > 20_000 { break; } } a";
        let expr = lang.create_expression(script).unwrap();
        let ex = exchange_with_body("test");
        let result = expr.evaluate(&ex).await;
        assert!(result.is_err(), "oversize array must trip max_array_size");
    }

    #[tokio::test]
    async fn test_rhai_oversize_map_trips_max_map_size() {
        let lang = RhaiLanguage::new();
        // Default max_map_size = 10_000.
        let script = "let m = #{}; loop { let k = m.len().to_string(); m[k] = 1; if m.len() > 20_000 { break; } } m";
        let expr = lang.create_expression(script).unwrap();
        let ex = exchange_with_body("test");
        let result = expr.evaluate(&ex).await;
        assert!(result.is_err(), "oversize map must trip max_map_size");
    }

    #[tokio::test]
    async fn test_rhai_with_limits_lowers_max_operations() {
        use camel_language_api::RhaiLimitsConfig;
        let limits = RhaiLimitsConfig {
            max_operations: Some(10),
            ..Default::default()
        };
        let lang = RhaiLanguage::with_limits(limits);
        // 100 cheap ops should trip a limit of 10.
        let expr = lang
            .create_expression("let x = 0; loop { x += 1; if x > 100 { break; } } x")
            .unwrap();
        let ex = exchange_with_body("test");
        let result = expr.evaluate(&ex).await;
        assert!(
            result.is_err(),
            "max_operations=10 should trip a 100-iteration loop"
        );
    }

    #[tokio::test]
    async fn test_rhai_with_limits_preserves_none_as_runtime_default() {
        use camel_language_api::RhaiLimitsConfig;
        // None should resolve to rust-camel default (100_000 ops), not upstream unlimited.
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig::default());
        let expr = lang.create_expression("loop {}").unwrap();
        let ex = exchange_with_body("test");
        assert!(
            expr.evaluate(&ex).await.is_err(),
            "default limits must still trip infinite loop"
        );
    }

    #[tokio::test]
    async fn test_rhai_timeout_fires_when_ops_limit_high() {
        use camel_language_api::RhaiLimitsConfig;
        // Ops limit high enough that the timeout deterministically wins
        // (rhai runs at opt-level 2 in tests); either guard must terminate
        // the script fast.
        let limits = RhaiLimitsConfig {
            max_operations: Some(500_000_000),
            execution_timeout_ms: Some(50),
            ..Default::default()
        };
        let lang = RhaiLanguage::with_limits(limits);
        // CPU-bound loop; the timeout must terminate it fast.
        let expr = lang.create_expression("loop {}").unwrap();
        let ex = exchange_with_body("test");
        let start = std::time::Instant::now();
        let result = expr.evaluate(&ex).await;
        let elapsed = start.elapsed();
        let err = result.expect_err("must error");
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "must terminate fast: {elapsed:?}"
        );
        assert!(
            matches!(
                &err,
                LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Timeout,
                    ..
                }
            ),
            "expected Timeout class, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn test_rhai_operations_limit_prevents_infinite_loop() {
        let lang = RhaiLanguage::new();
        // This script would loop forever without the operations limit
        let expr = lang
            .create_expression("let x = 0; loop { x += 1; } x")
            .unwrap();
        let ex = exchange_with_body("test");
        let result = expr.evaluate(&ex).await;
        assert!(result.is_err(), "should error due to operations limit");
        let err_msg = format!("{}", result.unwrap_err());
        assert!(
            err_msg.contains("operations") || err_msg.contains("limit"),
            "error should mention operations limit, got: {err_msg}"
        );
    }

    #[tokio::test]
    async fn test_rhai_empty_body() {
        // B1 (task 2.2): an Empty body binds as unit, not as an empty string.
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("body").unwrap();
        let ex = Exchange::new(Message::default());
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::Null);
    }

    #[tokio::test]
    async fn test_rhai_numeric_header() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(r#"header("count") + 1"#).unwrap();
        let mut msg = Message::default();
        msg.set_header("count", Value::Number(41.into()));
        let ex = Exchange::new(msg);
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::from(42));
    }

    #[tokio::test]
    async fn test_rhai_json_array_header_is_native_array() {
        // json_to_dynamic should convert JSON arrays to native Rhai arrays,
        // not to their string representation.
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(r#"header("items").len()"#).unwrap();
        let mut msg = Message::default();
        msg.set_header(
            "items",
            Value::Array(vec![
                Value::String("a".into()),
                Value::String("b".into()),
                Value::String("c".into()),
            ]),
        );
        let ex = Exchange::new(msg);
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(
            val,
            Value::from(3_i64),
            "array len should be 3, not a stringified value"
        );
    }

    #[tokio::test]
    async fn test_rhai_json_object_header_is_native_map() {
        // json_to_dynamic should convert JSON objects to native Rhai maps.
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(r#"header("obj")["key"]"#).unwrap();
        let mut msg = Message::default();
        // Build a JSON object via Value's FromStr impl (serde_json::Value)
        let obj: Value = r#"{"key": "value"}"#.parse().unwrap();
        msg.set_header("obj", obj);
        let ex = Exchange::new(msg);
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::String("value".to_string()));
    }

    #[tokio::test]
    async fn test_mutating_set_header_propagates_to_exchange() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["tenant"] = "acme""#)
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        expr.evaluate(&mut ex).await.unwrap();
        assert_eq!(
            ex.input.headers.get("tenant"),
            Some(&Value::String("acme".into()))
        );
    }

    #[tokio::test]
    async fn test_mutating_set_body_propagates_to_exchange() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"body = "modified""#)
            .unwrap();
        let mut ex = Exchange::new(Message::new("original"));
        expr.evaluate(&mut ex).await.unwrap();
        assert_eq!(ex.input.body.as_text(), Some("modified"));
    }

    #[tokio::test]
    async fn test_mutating_set_property_propagates_to_exchange() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"properties["auth"] = "ok""#)
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        expr.evaluate(&mut ex).await.unwrap();
        assert_eq!(ex.properties.get("auth"), Some(&Value::String("ok".into())));
    }

    #[tokio::test]
    async fn test_mutating_rollback_on_error() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["x"] = "modified"; throw "error""#)
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        ex.input
            .headers
            .insert("x".to_string(), Value::String("original".into()));
        let result = expr.evaluate(&mut ex).await;
        assert!(result.is_err());
        assert_eq!(
            ex.input.headers.get("x"),
            Some(&Value::String("original".into()))
        );
    }

    #[tokio::test]
    async fn test_mutating_rollback_on_error_includes_body() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"body = "modified"; throw "error""#)
            .unwrap();
        let mut ex = Exchange::new(Message::new("original"));
        let result = expr.evaluate(&mut ex).await;
        assert!(result.is_err());
        assert_eq!(ex.input.body.as_text(), Some("original"));
    }

    #[tokio::test]
    async fn test_mutating_rollback_on_error_includes_property() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"properties["p"] = "modified"; throw "error""#)
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        ex.properties
            .insert("p".to_string(), Value::String("original".into()));
        let result = expr.evaluate(&mut ex).await;
        assert!(result.is_err());
        assert_eq!(
            ex.properties.get("p"),
            Some(&Value::String("original".into()))
        );
    }

    #[tokio::test]
    async fn test_mutating_combined_read_write() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["out"] = headers["in"] + "_processed""#)
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        ex.input
            .headers
            .insert("in".to_string(), Value::String("value".into()));
        expr.evaluate(&mut ex).await.unwrap();
        assert_eq!(
            ex.input.headers.get("out"),
            Some(&Value::String("value_processed".into()))
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rhai_sandbox_blocks_import_with_canary() {
        // Canary secret exported by a tmp .rhai file. Sandbox must block the
        // import; the canary must not appear in any error message.
        let canary = "RC_D8F9_CANARY_42";
        let tmp = NamedTempFile::new().expect("create tmp file");
        let path_str = tmp
            .path()
            .to_str()
            .expect("tmp path is valid utf-8")
            .to_string();
        fs::write(tmp.path(), format!("export const secret = \"{canary}\";")) // allow-secret
            .expect("write tmp .rhai");

        // allow-secret: fixture script names a Rhai module member, not a credential
        let script = format!("import \"{path_str}\" as m; m::secret");

        let lang = RhaiLanguage::new();
        let ex = exchange_with_body("x");

        // Sandbox must block: either at compile (ParseError) or eval (EvalError).
        let err_msg = match lang.create_expression(&script) {
            Err(parse_err) => format!("{parse_err}"),
            Ok(expr) => match expr.evaluate(&ex).await {
                Ok(_) => panic!("sandbox should block import — got Ok value"),
                Err(eval_err) => format!("{eval_err}"),
            },
        };
        assert!(
            !err_msg.contains(canary),
            "canary leaked into error message: {err_msg}"
        );
    }

    #[tokio::test]
    async fn rhai_sandbox_blocks_eval_call() {
        // `eval` is disabled via disable_symbol — must fail at compile or eval
        // time. Dual-path shape matches T1: parse error and eval error are both
        // acceptable rejections.
        let lang = RhaiLanguage::new();
        let ex = exchange_with_body("x");
        let script = r#"eval("import \"x\" as m")"#;

        let err_msg = match lang.create_expression(script) {
            Err(parse_err) => format!("{parse_err}"),
            Ok(expr) => match expr.evaluate(&ex).await {
                Ok(v) => panic!("eval must be blocked — got Ok: {v:?}"),
                Err(eval_err) => format!("{eval_err}"),
            },
        };
        assert!(
            err_msg.to_lowercase().contains("eval"),
            "eval-related error expected, got: {err_msg}"
        );
    }

    #[tokio::test]
    async fn rhai_sandbox_blocks_network_symbol() {
        // Rhai 1.25.1 default has no `http` namespace; `http::get` must be
        // rejected at compile or eval time. If a future Rhai version ships HTTP
        // built-in, this test failing is the correct regression signal.
        let lang = RhaiLanguage::new();
        let ex = exchange_with_body("x");
        let script = r#"http::get("http://127.0.0.1:9")"#;

        let err_msg = match lang.create_expression(script) {
            Err(parse_err) => format!("{parse_err}"),
            Ok(expr) => match expr.evaluate(&ex).await {
                Ok(v) => panic!("http::get must be rejected — got Ok: {v:?}"),
                Err(eval_err) => format!("{eval_err}"),
            },
        };
        // Assertion is intentionally loose: we don't care about the exact error
        // text or variant. The test passes if any error happens (sandbox blocks)
        // and fails if the script evaluates successfully.
        let _ = err_msg; // string already validated by the match arms above
    }

    /// Regression test for FC-LANG-RECOMPILE: every `create_*` call must
    /// compile the script exactly ONCE (at create time, surfacing parse
    /// errors early), and every subsequent `evaluate`/`matches` call must
    /// REUSE the pre-compiled AST — never re-parse the source string.
    ///
    /// Implementation: a `#[cfg(test)]` thread-local `COMPILE_COUNT` is
    /// incremented at every compile call. The thread-local isolation makes
    /// the counter robust against parallel test execution (each test thread
    /// has its own counter, so other tests' compiles are not visible).
    #[tokio::test]
    async fn test_compile_count_expression_is_two_per_create() {
        use super::COMPILE_COUNT;
        let lang = RhaiLanguage::new();
        let ex = exchange_with_body("test");

        let before = COMPILE_COUNT.with(|c| c.get());
        let expr = lang.create_expression("body + 1").unwrap();
        let after_create = COMPILE_COUNT.with(|c| c.get());
        // Two-AST discipline: walk-AST (None) + exec-AST (Simple).
        assert_eq!(
            after_create - before,
            2,
            "create_expression must compile exactly twice (delta={})",
            after_create - before
        );

        for _ in 0..3 {
            let _ = expr.evaluate(&ex).await.unwrap();
        }
        let after_evals = COMPILE_COUNT.with(|c| c.get());
        assert_eq!(
            after_evals - after_create,
            0,
            "evaluate must not re-compile (delta={})",
            after_evals - after_create
        );
    }

    #[tokio::test]
    async fn test_compile_count_predicate_is_two_per_create() {
        use super::COMPILE_COUNT;
        let lang = RhaiLanguage::new();
        let ex = exchange_with_body("test");

        let before = COMPILE_COUNT.with(|c| c.get());
        let pred = lang
            .create_predicate(r#"header("type") == "order""#)
            .unwrap();
        let after_create = COMPILE_COUNT.with(|c| c.get());
        // Two-AST discipline: walk-AST (None) + exec-AST (Simple).
        assert_eq!(
            after_create - before,
            2,
            "create_predicate must compile exactly twice (delta={})",
            after_create - before
        );

        for _ in 0..3 {
            let _ = pred.matches(&ex).await.unwrap();
        }
        let after_evals = COMPILE_COUNT.with(|c| c.get());
        assert_eq!(
            after_evals - after_create,
            0,
            "matches must not re-compile (delta={})",
            after_evals - after_create
        );
    }

    #[tokio::test]
    async fn test_compile_count_mutating_expression_is_one_per_create() {
        use super::COMPILE_COUNT;
        let lang = RhaiLanguage::new();

        let before = COMPILE_COUNT.with(|c| c.get());
        let expr = lang
            .create_mutating_expression(r#"headers["x"] = "y""#)
            .unwrap();
        let after_create = COMPILE_COUNT.with(|c| c.get());
        assert_eq!(
            after_create - before,
            1,
            "create_mutating_expression must compile exactly once (delta={})",
            after_create - before
        );

        for _ in 0..3 {
            let mut ex = Exchange::new(Message::default());
            let _ = expr.evaluate(&mut ex).await.unwrap();
        }
        let after_evals = COMPILE_COUNT.with(|c| c.get());
        assert_eq!(
            after_evals - after_create,
            0,
            "mutating evaluate must not re-compile (delta={})",
            after_evals - after_create
        );
    }

    #[test]
    fn resolve_rhai_limits_threads_max_call_levels() {
        // Default pins 64, removing the upstream 8-debug/64-release asymmetry (rc-dip6).
        let default = super::resolve_rhai_limits(&super::RhaiLimitsConfig::default());
        assert_eq!(default.max_call_levels, 64);
        // A custom override flows through resolve.
        let custom = super::resolve_rhai_limits(&super::RhaiLimitsConfig {
            max_call_levels: Some(16),
            ..Default::default()
        });
        assert_eq!(custom.max_call_levels, 16);
    }

    // ── Rhai string .replace() characterization (demo-found footgun) ──
    //
    // A demo reported `body.replace(",", "%2C")` "returns empty silently,
    // no error". Root cause captured by these tests: Rhai's `replace`
    // (registered by `StandardPackage`) is an IN-PLACE `&mut` method that
    // returns unit `()`. It does NOT return a new string like most
    // languages' replace. Consequences:
    //
    //   - statement form  `body.replace(...)`     → works (mutates in place)
    //   - expression form `body.replace(...)`     → evaluates to `()` (Null)
    //   - assignment form `body = body.replace()` → wrong: RHS is `()`, so the
    //     task 2.3 transaction records an explicit body assignment and writes
    //     `Empty` (the replaced string is discarded) — or, for a header entry,
    //     the value becomes Null. No error is emitted.
    //
    // These tests pin the actual behaviour so a future Rhai upgrade that
    // changes the `replace` signature is caught, and so the footgun is
    // documented in the test suite.

    /// Statement form (CORRECT usage): mutates `body` in place.
    #[tokio::test]
    async fn rhai_replace_statement_mutates_body_in_place() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"body.replace(",", "%2C")"#)
            .expect("replace must compile");
        let mut ex = exchange_with_body("bbox=1,2,3,4");
        expr.evaluate(&mut ex).await.expect("replace must eval");
        assert_eq!(
            ex.input.body.as_text(),
            Some("bbox=1%2C2%2C3%2C4"),
            "in-place replace must update body"
        );
    }

    /// Expression form (FOOTGUN): `.replace(...)` evaluates to `()` because
    /// the method returns unit. In a read-only expression the call is now
    /// rejected at create time; in a mutating script using it as a value
    /// yields Null.
    #[tokio::test]
    async fn rhai_replace_expression_returns_unit_not_a_string() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"body.replace(",", "%2C")"#)
            .expect("replace must compile");
        let mut ex = exchange_with_body("bbox=1,2,3,4");
        let val = expr.evaluate(&mut ex).await.expect("replace must eval");
        assert_eq!(
            val,
            Value::Null,
            "replace returns unit, not the replaced string"
        );
    }

    /// Assignment form (FOOTGUN): `body = body.replace(...)` mutates `body`
    /// in place and then assigns the method's unit result to it. The task 2.3
    /// transaction detects the assignment (unit differs from the original
    /// string) and writes the body back as `Empty` — the replaced string is
    /// discarded, never silently kept.
    #[tokio::test]
    async fn rhai_replace_assigned_to_body_becomes_empty() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"body = body.replace(",", "%2C")"#)
            .expect("replace must compile");
        let mut ex = exchange_with_body("bbox=1,2,3,4");
        expr.evaluate(&mut ex).await.expect("replace must eval");
        assert!(
            matches!(ex.input.body, Body::Empty),
            "assignment form assigns unit: body becomes Empty, got {:?}",
            ex.input.body
        );
    }

    /// Header assignment form (FOOTGUN): `h["k"] = h["k"].replace(...)`
    /// writes unit into the map entry, so the header value becomes Null.
    #[tokio::test]
    async fn rhai_replace_assigned_to_header_becomes_null() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["url"] = headers["url"].replace(",", "%2C")"#)
            .expect("replace must compile");
        let mut ex = exchange_with_body("x");
        ex.input.headers.insert(
            "url".to_string(),
            Value::String("http://x/wfs?bbox=1,2,3,4".into()),
        );
        expr.evaluate(&mut ex).await.expect("replace must eval");
        assert_eq!(
            ex.input.headers.get("url"),
            Some(&Value::Null),
            "header assignment form is a footgun: value silently becomes Null"
        );
    }

    // ── language-value-boundary task 1.7 ──
    //
    // Structured, redacted error mapping; strict-bool predicates; read-only
    // mutation rejection. The tests below pin the NEW contract; they were
    // written red first (against the old stringly/coercing behavior).

    /// Trusted route metadata for `to_expression_failed` renderings.
    fn eval_meta() -> EvalMeta {
        EvalMeta {
            language: "rhai".to_string(),
            route_id: "route".to_string(),
            step_id: "step".to_string(),
            verb: "set_property".to_string(),
            target: Some("body".to_string()),
        }
    }

    #[tokio::test]
    async fn parse_float_error_is_class_and_position_only() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression(r#""SECRET".parse_float()"#)
            .expect("compile must succeed (raw parse errors surface at eval)");
        let ex = exchange_with_body("test");
        let err = expr.evaluate(&ex).await.expect_err("parse_float must fail");
        assert!(
            matches!(
                &err,
                LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Arithmetic,
                    ..
                }
            ),
            "expected Arithmetic EvalFailure, got: {err:?}"
        );
        // Every rendering of the error chain must be redacted.
        let dbg = format!("{err:?}");
        let disp = format!("{err}");
        let camel = format!("{}", to_expression_failed(err, &eval_meta()));
        for rendering in [&dbg, &disp, &camel] {
            assert!(!rendering.contains("SECRET"), "secret leaked: {rendering}");
        }
    }

    #[tokio::test]
    async fn predicate_non_bool_is_type_mismatch() {
        let lang = RhaiLanguage::new();
        let ex = exchange_with_body("test");

        let pred = lang.create_predicate(r#""false""#).expect("compile");
        let err = pred
            .matches(&ex)
            .await
            .expect_err("string predicate must not coerce");
        assert!(
            matches!(
                &err,
                LanguageError::TypeMismatch {
                    expected,
                    actual,
                    ..
                } if expected == "bool" && actual == "string"
            ),
            "expected bool/string TypeMismatch, got: {err:?}"
        );

        let pred = lang.create_predicate("42").expect("compile");
        let err = pred
            .matches(&ex)
            .await
            .expect_err("number predicate must not coerce");
        assert!(
            matches!(
                &err,
                LanguageError::TypeMismatch {
                    expected,
                    actual,
                    ..
                } if expected == "bool" && actual == "number"
            ),
            "expected bool/number TypeMismatch, got: {err:?}"
        );

        let pred = lang.create_predicate("true").expect("compile");
        assert!(pred.matches(&ex).await.expect("bool predicate matches"));
    }

    #[tokio::test]
    async fn predicate_null_is_type_mismatch() {
        let lang = RhaiLanguage::new();
        let pred = lang.create_predicate("()").expect("compile");
        let ex = exchange_with_body("test");
        let err = pred
            .matches(&ex)
            .await
            .expect_err("null must not coerce to false");
        assert!(
            matches!(
                &err,
                LanguageError::TypeMismatch {
                    expected,
                    actual,
                    ..
                } if expected == "bool" && actual == "null"
            ),
            "expected bool/null TypeMismatch, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn read_only_set_property_is_compile_error() {
        let lang = RhaiLanguage::new();
        for script in [r#"set_property("k", 1)"#, r#"set_header("k", 1)"#] {
            let Err(err) = lang.create_expression(script) else {
                panic!("read-only setter must be rejected at create time: {script}");
            };
            assert!(
                matches!(&err, LanguageError::ParseError { reason, .. } if reason.contains("script:")),
                "expected ParseError mentioning `script:`, got: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn nested_read_only_setter_is_compile_error() {
        let lang = RhaiLanguage::new();
        let Err(err) = lang.create_expression(r#"if true { set_property("k", 1) }"#) else {
            panic!("setter nested in a block must be rejected");
        };
        assert!(
            matches!(&err, LanguageError::ParseError { .. }),
            "expected ParseError, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn read_only_method_call_is_compile_error() {
        let lang = RhaiLanguage::new();
        let cases = [
            ("headers.clear()", "`clear()` mutates `headers`"),
            (r#"headers.remove("x")"#, "`remove()` mutates `headers`"),
            ("properties.clear()", "`clear()` mutates `properties`"),
            (r#"body.append("x")"#, "`append()` mutates `body`"),
            (r#"headers.get("a").clear()"#, "`clear()` mutates `headers`"),
            (r#"headers["a"].clear()"#, "`clear()` mutates `headers`"),
            (
                r#"headers.remove("x").len()"#,
                "`remove()` mutates `headers`",
            ),
            (
                r#"headers.remove("a")["b"]"#,
                "`remove()` mutates `headers`",
            ),
            (
                r#"headers.remove("a")["b"].len()"#,
                "`remove()` mutates `headers`",
            ),
            (
                r#"let k = 0; headers[k].remove("x")"#,
                "`remove()` mutates `headers`",
            ),
            (
                r#"headers[0].get("b").clear()"#,
                "`clear()` mutates `headers`",
            ),
            (
                "let k = 0; headers[k][0].clear()",
                "`clear()` mutates `headers`",
            ),
            (
                r#"headers.get("a")[0][1].clear()"#,
                "`clear()` mutates `headers`",
            ),
            (
                "properties.keys().clear()",
                "`clear()` mutates `properties`",
            ),
            ("if true { headers.clear() }", "`clear()` mutates `headers`"),
            (
                "headers.clear(); headers.len()",
                "`clear()` mutates `headers`",
            ),
        ];
        for (script, fragment) in cases {
            let Err(err) = lang.create_expression(script) else {
                panic!("read-only method mutation must be rejected at create time: {script}");
            };
            assert!(
                matches!(
                    &err,
                    LanguageError::ParseError { reason, .. }
                        if reason.contains(fragment) && reason.contains("script:")
                ),
                "expected ParseError naming `{fragment}` and `script:` for {script}, got: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn read_only_method_call_predicate_is_compile_error() {
        let lang = RhaiLanguage::new();
        let cases = [
            ("headers.clear()", "`clear()` mutates `headers`"),
            (r#"headers.remove("x")"#, "`remove()` mutates `headers`"),
        ];
        for (script, fragment) in cases {
            let Err(err) = lang.create_predicate(script) else {
                panic!("read-only predicate method mutation must be rejected: {script}");
            };
            assert!(
                matches!(
                    &err,
                    LanguageError::ParseError { reason, .. }
                        if reason.contains(fragment) && reason.contains("script:")
                ),
                "expected ParseError naming `{fragment}` and `script:` for {script}, got: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn read_only_operand_mutation_names_operand_root() {
        let lang = RhaiLanguage::new();
        let Err(err) = lang.create_expression(r#"headers[properties.remove("key")]"#) else {
            panic!("operand method mutation on a root must be rejected");
        };
        let LanguageError::ParseError { reason, .. } = &err else {
            panic!("expected ParseError, got: {err:?}");
        };
        assert!(
            reason.contains("`remove()` mutates `properties`"),
            "diagnostic must name the operand root, got: {reason}"
        );
        assert!(
            !reason.contains("mutates `headers`"),
            "diagnostic must not name the receiver root, got: {reason}"
        );
    }

    #[tokio::test]
    async fn read_only_computed_index_on_local_accepted() {
        let lang = RhaiLanguage::new();
        lang.create_expression(r#"let keys = #{a: "x"}; headers[keys.remove("a")]"#)
            .expect("computed index on a local must compile");
        lang.create_expression("let local = #{a: #{}}; local[body].clear()")
            .expect("local receiver with a body bracket operand must compile");
    }

    #[tokio::test]
    async fn read_only_pure_method_calls_accepted() {
        let lang = RhaiLanguage::new();
        for script in [
            "headers.len()",
            r#"headers.get("a")"#,
            "properties.keys()",
            "properties.is_empty()",
            "body.len",
            "body.trim()",
            "headers.len().to_string()",
            r#"headers["k"]"#,
            "headers.filter(|k, v| true)",
        ] {
            lang.create_expression(script)
                .expect("pure read-only method call must compile");
        }
    }

    #[tokio::test]
    async fn mutating_mode_accepts_method_calls() {
        let lang = RhaiLanguage::new();
        lang.create_mutating_expression("headers.clear()")
            .expect("mutating mode must accept method calls");
    }

    #[tokio::test]
    async fn limit_error_class_is_limit_not_runtime() {
        use camel_language_api::RhaiLimitsConfig;
        let limits = RhaiLimitsConfig {
            max_operations: Some(10),
            ..Default::default()
        };
        let lang = RhaiLanguage::with_limits(limits);
        let expr = lang.create_expression("loop { }").expect("compile");
        let ex = exchange_with_body("test");
        let err = expr.evaluate(&ex).await.expect_err("must trip the limit");
        assert!(
            matches!(
                &err,
                LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Limit,
                    ..
                }
            ),
            "expected Limit class, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn wrapped_error_in_function_classifies_inner() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression(r#"fn f() { "no".parse_float(); } f()"#)
            .expect("compile");
        let ex = exchange_with_body("test");
        let err = expr.evaluate(&ex).await.expect_err("must fail");
        match &err {
            LanguageError::EvalFailure {
                class, position, ..
            } => {
                assert!(
                    matches!(class, ExpressionErrorClass::Arithmetic),
                    "inner Arithmetic must not collapse to Runtime, got: {class:?}"
                );
                let pos = position.expect("deepest available position must be reported");
                assert_eq!(pos.line, 1, "position must be inside the script: {pos}");
            }
            other => panic!("expected EvalFailure, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn throw_text_mentioning_marker_stays_runtime() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression(r#"throw "StreamBodyRef""#)
            .expect("compile");
        let ex = exchange_with_body("test");
        let err = expr.evaluate(&ex).await.expect_err("throw must fail");
        assert!(
            matches!(
                &err,
                LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Runtime,
                    detail: None,
                    ..
                }
            ),
            "thrown text must stay Runtime and redacted, got: {err:?}"
        );
        assert!(!format!("{err:?}").contains("StreamBodyRef"));
        assert!(!format!("{err}").contains("StreamBodyRef"));
    }

    #[tokio::test]
    async fn read_only_sentinel_text_throw_stays_runtime() {
        // Spoof attempt: the operator controls the thrown value. Even the
        // exact string once used as the guard sentinel must not be
        // reclassified as a `Body::Stream` conversion on a Text body. The
        // guard sentinel is a private typed payload, not a string, so no
        // user-visible value can imitate it.
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression(r#"throw "STREAM_SENTINEL""#)
            .expect("compile");
        let ex = exchange_with_body("test");
        let err = expr.evaluate(&ex).await.expect_err("throw must fail");
        assert!(
            matches!(
                &err,
                LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Runtime,
                    detail: None,
                    ..
                }
            ),
            "thrown sentinel text must stay Runtime and redacted, got: {err:?}"
        );
        assert!(
            !matches!(&err, LanguageError::ConversionError { .. }),
            "thrown text must not become a conversion refusal: {err:?}"
        );
        for rendering in [format!("{err:?}"), format!("{err}")] {
            assert!(
                !rendering.contains("STREAM_SENTINEL"),
                "thrown value leaked: {rendering}"
            );
        }
    }

    #[tokio::test]
    async fn mutating_sentinel_text_throw_stays_runtime() {
        // Same spoof attempt on the mutating path: a Text body plus
        // `throw "STREAM_SENTINEL"` is a plain redacted runtime failure, and
        // the exchange is unchanged (implicit rollback).
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"throw "STREAM_SENTINEL""#)
            .expect("compile");
        let mut ex = exchange_with_body("test");
        let err = expr.evaluate(&mut ex).await.expect_err("throw must fail");
        assert!(
            matches!(
                &err,
                LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Runtime,
                    detail: None,
                    ..
                }
            ),
            "thrown sentinel text must stay Runtime and redacted, got: {err:?}"
        );
        assert!(
            !matches!(&err, LanguageError::ConversionError { .. }),
            "thrown text must not become a conversion refusal: {err:?}"
        );
        for rendering in [format!("{err:?}"), format!("{err}")] {
            assert!(
                !rendering.contains("STREAM_SENTINEL"),
                "thrown value leaked: {rendering}"
            );
        }
        assert_eq!(ex.input.body.as_text(), Some("test"), "rollback must hold");
    }

    #[tokio::test]
    async fn timeout_maps_to_timeout_class() {
        use camel_language_api::RhaiLimitsConfig;
        // Ops limit high enough that the 20 ms timeout always wins (rhai runs
        // at opt-level 2 in tests, so an empty loop burns millions of
        // operations per millisecond); the detached worker still terminates
        // on its own afterwards.
        let limits = RhaiLimitsConfig {
            max_operations: Some(500_000_000),
            execution_timeout_ms: Some(20),
            ..Default::default()
        };
        let lang = RhaiLanguage::with_limits(limits);
        let expr = lang.create_expression("loop {}").expect("compile");
        let ex = exchange_with_body("test");
        let err = expr.evaluate(&ex).await.expect_err("timeout must fire");
        assert!(
            matches!(
                &err,
                LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Timeout,
                    ..
                }
            ),
            "expected Timeout class, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn throw_still_redacted() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression(r#"throw "SECRET""#)
            .expect("compile");
        let ex = exchange_with_body("test");
        let err = expr.evaluate(&ex).await.expect_err("throw must fail");
        assert!(
            matches!(
                &err,
                LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Runtime,
                    ..
                }
            ),
            "expected Runtime class, got: {err:?}"
        );
        let dbg = format!("{err:?}");
        let disp = format!("{err}");
        let camel = format!("{}", to_expression_failed(err, &eval_meta()));
        for rendering in [&dbg, &disp, &camel] {
            assert!(!rendering.contains("SECRET"), "secret leaked: {rendering}");
        }
    }

    // ── language-value-boundary task 2.2: native body exposure (B1) ──
    //
    // Eager bodies bind natively (string / map / array / blob / unit);
    // streaming bodies bind as an access-aware refusal marker
    // (`StreamBodyRef`). Any materializing read of the marker fails with a
    // typed `ConversionError { source_type: "Body::Stream" }`; a script that
    // never materializes the stream succeeds and the stream handle stays
    // bit-identical and unconsumed. These tests pin the spike table so a
    // rhai upgrade that changes clone or optimization semantics surfaces.

    use bytes::Bytes;
    use camel_api::error::CamelError;
    use camel_api::{Body, StreamBody};
    use futures::stream::{BoxStream, StreamExt};
    use std::sync::Arc;

    /// Shared handle to a stream body's inner stream (identity + unconsumed
    /// assertions).
    type StreamHandle =
        Arc<tokio::sync::Mutex<Option<BoxStream<'static, Result<Bytes, CamelError>>>>>;

    /// An exchange with a streaming body plus its inner stream handle.
    fn stream_exchange() -> (Exchange, StreamHandle) {
        let stream: BoxStream<'static, Result<Bytes, CamelError>> =
            futures::stream::empty().boxed();
        let handle = Arc::new(tokio::sync::Mutex::new(Some(stream)));
        let msg = Message {
            body: Body::Stream(StreamBody {
                stream: handle.clone(),
                metadata: Default::default(),
            }),
            ..Default::default()
        };
        (Exchange::new(msg), handle)
    }

    fn assert_stream_body_conversion(err: &LanguageError) {
        assert!(
            matches!(
                err,
                LanguageError::ConversionError { source_type, .. }
                    if source_type == "Body::Stream"
            ),
            "expected Body::Stream ConversionError, got: {err:?}"
        );
    }

    fn assert_body_still_stream(ex: &Exchange, handle: &StreamHandle) {
        match &ex.input.body {
            Body::Stream(sb) => {
                assert!(
                    Arc::ptr_eq(&sb.stream, handle),
                    "stream identity must be unchanged"
                );
                assert!(
                    sb.stream.try_lock().expect("stream mutex").is_some(),
                    "stream must be unconsumed"
                );
            }
            other => panic!("body must remain Body::Stream, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn json_body_reads_as_map() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(r#"type_of(body) == "map""#).unwrap();
        let obj: Value = r#"{"n":1}"#.parse().unwrap();
        let ex = Exchange::new(Message::new(obj));
        assert_eq!(expr.evaluate(&ex).await.unwrap(), Value::Bool(true));
    }

    #[tokio::test]
    async fn xml_body_reads_as_string_and_keeps_variant() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(r#"body == "<a/>""#).unwrap();
        let msg = Message {
            body: Body::Xml("<a/>".to_string()),
            ..Default::default()
        };
        let ex = Exchange::new(msg);
        assert_eq!(expr.evaluate(&ex).await.unwrap(), Value::Bool(true));
        assert!(
            matches!(ex.input.body, Body::Xml(_)),
            "read-only eval must keep the Xml variant"
        );
    }

    #[tokio::test]
    async fn bytes_body_reads_as_blob() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression(r#"type_of(body) == "blob""#)
            .unwrap();
        let msg = Message {
            body: Body::Bytes(Bytes::from(vec![1_u8, 2])),
            ..Default::default()
        };
        let ex = Exchange::new(msg);
        assert_eq!(expr.evaluate(&ex).await.unwrap(), Value::Bool(true));
    }

    #[tokio::test]
    async fn empty_body_is_unit() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(r#"type_of(body) == "()""#).unwrap();
        let ex = Exchange::new(Message::default());
        assert_eq!(expr.evaluate(&ex).await.unwrap(), Value::Bool(true));
    }

    #[tokio::test]
    async fn marker_named_missing_function_stays_function_not_found() {
        // A missing function whose CALLEE NAME contains the marker name must
        // not be reclassified as a stream conversion. Only the operand-type
        // list of the engine's `ErrorFunctionNotFound` signature may name the
        // marker, and only as an exact `StreamBodyRef` token.
        for script in ["StreamBodyRef()", "not_StreamBodyRef_fn()"] {
            let lang = RhaiLanguage::new();
            let expr = lang.create_expression(script).expect("compile");
            let ex = exchange_with_body("test");
            let err = expr.evaluate(&ex).await.expect_err("missing fn must fail");
            assert!(
                matches!(
                    &err,
                    LanguageError::EvalFailure {
                        class: ExpressionErrorClass::FunctionNotFound,
                        ..
                    }
                ),
                "{script}: expected FunctionNotFound, got: {err:?}"
            );
            assert!(
                !matches!(&err, LanguageError::ConversionError { .. }),
                "{script}: callee name must not map to conversion: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn stream_body_fails_loudly_when_read() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("body.to_string()").unwrap();
        let (ex, _handle) = stream_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("reading a stream body must refuse");
        assert_stream_body_conversion(&err);
    }

    #[tokio::test]
    async fn stream_body_untouched_script_succeeds() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["h"] = "v""#)
            .unwrap();
        let (mut ex, handle) = stream_exchange();
        expr.evaluate(&mut ex)
            .await
            .expect("a script that never touches the stream body must succeed");
        assert_eq!(ex.input.headers.get("h").and_then(Value::as_str), Some("v"));
        assert_body_still_stream(&ex, &handle);
    }

    #[tokio::test]
    async fn header_only_predicate_passes_stream_body() {
        // A read-only predicate that only reads a header must not probe the
        // stream marker: the body stays the same unconsumed stream.
        let lang = RhaiLanguage::new();
        let pred = lang
            .create_predicate(r#"header("type") == "order""#)
            .unwrap();
        let (mut ex, handle) = stream_exchange();
        ex.input
            .set_header("type", Value::String("order".to_string()));
        assert!(
            pred.matches(&ex)
                .await
                .expect("header-only predicate must not touch the stream"),
            "header-only predicate must match"
        );
        assert_body_still_stream(&ex, &handle);
    }

    #[tokio::test]
    async fn header_only_script_passes_stream_body() {
        // `set_header()` is not registered; map assignment is the mutation
        // surface. A header-only script must not materialize the marker.
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["x"] = "1""#)
            .unwrap();
        let (mut ex, handle) = stream_exchange();
        expr.evaluate(&mut ex)
            .await
            .expect("header-only script must not touch the stream");
        assert_eq!(ex.input.headers.get("x").and_then(Value::as_str), Some("1"));
        assert_body_still_stream(&ex, &handle);
    }

    #[tokio::test]
    async fn stream_body_index_and_arithmetic_fail_loudly() {
        // `body[0]`: indexing raises ErrorIndexingType (type list names the
        // marker); `body + 1` and `body == body`: registered guard sentinel.
        for script in ["body[0]", "body + 1", "body == body"] {
            let lang = RhaiLanguage::new();
            let expr = lang.create_expression(script).unwrap();
            let (ex, _handle) = stream_exchange();
            let err = expr
                .evaluate(&ex)
                .await
                .expect_err("stream access must refuse with a conversion error");
            assert_stream_body_conversion(&err);
        }
    }

    #[tokio::test]
    async fn stream_body_bare_read_in_result_position_fails() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("body").unwrap();
        let (ex, _handle) = stream_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("marker result must be rejected by the result converter");
        assert_stream_body_conversion(&err);
    }

    #[tokio::test]
    async fn stream_body_alias_fails_on_use() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression("let x = body; x.to_string()")
            .unwrap();
        let (ex, _handle) = stream_exchange();
        let err = expr.evaluate(&ex).await.expect_err("alias use must refuse");
        assert_stream_body_conversion(&err);
    }

    #[tokio::test]
    async fn stream_body_type_of_returns_marker_name_documented() {
        // Documented exception 1: `type_of` reads the static type name
        // without cloning the marker (reads=0) — no stream data accessed.
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("type_of(body)").unwrap();
        let (ex, _handle) = stream_exchange();
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::String("StreamBodyRef".to_string()));
    }

    #[tokio::test]
    async fn stream_body_read_discarded_result_fails() {
        // The clone counter catches captures whose value is never used.
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("let x = body; 42").unwrap();
        let (ex, _handle) = stream_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("vanished capture must refuse");
        assert_stream_body_conversion(&err);
    }

    #[tokio::test]
    async fn stream_body_caught_method_read_is_suppressed_e7() {
        // Guard hits whose failures are handled in-script are forgiven
        // (E7 in-script error handling): the outer fallback variable wins.
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression(
                "let r = 0; try { body.to_string(); r = 1; } catch (err) { r = 42; } r",
            )
            .unwrap();
        let (ex, _handle) = stream_exchange();
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::from(42));
    }

    #[tokio::test]
    async fn stream_body_caught_index_read_is_suppressed_e7() {
        // Indexing raises BEFORE cloning the marker (reads=0), so the
        // structured failure is an ordinary, fully suppressible script error.
        // rhai 1.26 discards the catch block's value: a try-catch whose
        // catch ran evaluates to unit (pinned with the spike row: Ok).
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression("try { let a = body[0]; 1 } catch (err) { 42 }")
            .unwrap();
        let (ex, _handle) = stream_exchange();
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::Null);
    }

    #[tokio::test]
    async fn stream_body_caught_comparison_is_suppressed_e7() {
        // Binary guard counts both operand clones (2 reads / 2 hits),
        // forgiven when caught in-script.
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression("let r = 0; try { r = (body == body); } catch (err) { r = 42; } r")
            .unwrap();
        let (ex, _handle) = stream_exchange();
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::from(42));
    }

    #[tokio::test]
    async fn stream_body_capture_after_caught_guard_still_fails() {
        // A forgiven guard hit does not license a later RAW capture
        // (reads=2 > hits=1): the post-eval rule still refuses.
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression(
                "let r = 0; try { body.to_string(); r = 1; } catch (err) { r = 2; }; let x = body; 99",
            )
            .unwrap();
        let (ex, _handle) = stream_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("raw capture after a caught guard must refuse");
        assert_stream_body_conversion(&err);
    }

    #[tokio::test]
    async fn stream_body_caught_unsupported_op_still_fails() {
        // Documented residue: an operation OUTSIDE the registered guard
        // surface (`%`) that is CAUGHT in-script still fails post-eval —
        // rhai exposes no caught-error hook, so the boundary refusal cannot
        // see the catch. No partial mutation and the stream stays intact.
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(
                "let r = 0; try { let q = body % 1; r = 1; } catch (err) { r = 42; } r",
            )
            .unwrap();
        let (mut ex, handle) = stream_exchange();
        let err = expr
            .evaluate(&mut ex)
            .await
            .expect_err("unsupported-op residue must refuse");
        assert_stream_body_conversion(&err);
        assert_body_still_stream(&ex, &handle);
        assert!(ex.input.headers.is_empty(), "no partial mutation");
        assert!(ex.properties.is_empty(), "no partial mutation");
    }

    #[tokio::test]
    async fn stream_body_block_capture_fails() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("{ let x = body; } 42").unwrap();
        let (ex, _handle) = stream_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("block-scoped capture must refuse");
        assert_stream_body_conversion(&err);
    }

    #[tokio::test]
    async fn stream_body_alias_overwritten_fails() {
        // Overwritten aliases still counted as materializations.
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("let x = body; x = 0; 42").unwrap();
        let (ex, _handle) = stream_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("overwritten alias must refuse");
        assert_stream_body_conversion(&err);
    }

    #[tokio::test]
    async fn stream_body_nested_in_array_fails() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("let x = [body]; 42").unwrap();
        let (ex, _handle) = stream_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("array nesting must refuse");
        assert_stream_body_conversion(&err);
    }

    #[tokio::test]
    async fn stream_body_fn_arg_fails() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("fn f(v) { 42 } f(body)").unwrap();
        let (ex, _handle) = stream_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("marker as function argument must refuse");
        assert_stream_body_conversion(&err);
    }

    #[tokio::test]
    async fn stream_body_discarded_statement_is_noop() {
        // Documented exception 2: a bare discarded statement-expression is
        // folded away by the Simple exec-AST — nothing materializes.
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("body; 42").unwrap();
        let (ex, _handle) = stream_exchange();
        let val = expr.evaluate(&ex).await.unwrap();
        assert_eq!(val, Value::from(42));
    }

    #[tokio::test]
    async fn stream_body_overwrite_assignment_allowed() {
        let lang = RhaiLanguage::new();

        // Plain assignment replaces the marker without materializing it.
        let expr = lang
            .create_mutating_expression(r#"body = "replacement""#)
            .unwrap();
        let (mut ex, _handle) = stream_exchange();
        expr.evaluate(&mut ex).await.unwrap();
        assert_eq!(ex.input.body.as_text(), Some("replacement"));

        // A read in the SAME script returns the replaced value.
        let expr = lang
            .create_mutating_expression(r#"body = "r"; body"#)
            .unwrap();
        let (mut ex, _handle) = stream_exchange();
        let val = expr.evaluate(&mut ex).await.unwrap();
        assert_eq!(val, Value::String("r".to_string()));
        assert_eq!(ex.input.body.as_text(), Some("r"));
    }

    #[tokio::test]
    async fn stream_body_read_after_replacement_succeeds() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"body = "r"; body.to_string()"#)
            .unwrap();
        let (mut ex, _handle) = stream_exchange();
        let val = expr.evaluate(&mut ex).await.unwrap();
        assert_eq!(val, Value::String("r".to_string()));
        assert_eq!(ex.input.body.as_text(), Some("r"));
    }

    // ── language-value-boundary task 2.3: mutating-script transaction (B2 + B3) ──
    //
    // The write-back is validate-all-then-commit: the evaluator compares the
    // pre-eval snapshots with the post-eval scope using a recursive,
    // TYPE-SENSITIVE comparison (an int-to-float change is a change, even
    // though rhai's `==` treats `1 == 1.0` as true). Only added/changed/
    // removed entries are converted (generic targets only) and committed;
    // untouched entries keep their original value and variant, and a
    // conversion failure leaves the exchange untouched.

    #[tokio::test]
    async fn header_only_script_preserves_json_body_bit_identical() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["h"] = "v""#)
            .unwrap();
        let json: Value = r#"{"a":[1,2]}"#.parse().unwrap();
        let before = json.to_string();
        let mut ex = Exchange::new(Message::new(Body::Json(json)));
        expr.evaluate(&mut ex).await.unwrap();
        match &ex.input.body {
            Body::Json(v) => assert_eq!(v.to_string(), before, "body must be bit-identical"),
            other => panic!("body variant must stay Json, got {other:?}"),
        }
        assert_eq!(ex.input.headers.get("h"), Some(&Value::String("v".into())));
    }

    #[tokio::test]
    async fn header_only_script_preserves_xml_body_variant() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["h"] = "v""#)
            .unwrap();
        let msg = Message {
            body: Body::Xml("<a/>".to_string()),
            ..Default::default()
        };
        let mut ex = Exchange::new(msg);
        expr.evaluate(&mut ex).await.unwrap();
        match &ex.input.body {
            Body::Xml(s) => assert_eq!(s, "<a/>"),
            other => panic!("body variant must stay Xml, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn empty_body_stays_empty() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["h"] = "v""#)
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        expr.evaluate(&mut ex).await.unwrap();
        assert!(
            matches!(ex.input.body, Body::Empty),
            "Empty must not become Text(\"\")"
        );
    }

    #[tokio::test]
    async fn untouched_map_property_stays_object() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"properties["other"] = 1"#)
            .unwrap();
        let map: Value = r#"{"a":[1,2]}"#.parse().unwrap();
        let mut ex = Exchange::new(Message::default());
        ex.properties.insert("m".to_string(), map.clone());
        expr.evaluate(&mut ex).await.unwrap();
        let stored = ex.properties.get("m").expect("m must remain");
        assert!(
            stored.is_object(),
            "untouched map must stay an object, got {stored:?}"
        );
        assert_eq!(stored, &map);
    }

    #[tokio::test]
    async fn removed_header_is_removed() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers.remove("x")"#)
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        ex.input.headers.insert("x".to_string(), Value::from(1));
        expr.evaluate(&mut ex).await.unwrap();
        assert!(
            !ex.input.headers.contains_key("x"),
            "removed header must be gone"
        );
    }

    #[tokio::test]
    async fn body_assignment_writes_json() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"body = #{ "k": 1 };"#)
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        expr.evaluate(&mut ex).await.unwrap();
        let expected: Value = r#"{"k":1}"#.parse().unwrap();
        assert_eq!(ex.input.body, Body::Json(expected));
    }

    #[tokio::test]
    async fn conversion_failure_commits_nothing() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(
                r#"headers["h"] = "changed"; properties["ok"] = 1; properties["bad"] = 0.0/0.0;"#,
            )
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        ex.input
            .headers
            .insert("h".to_string(), Value::String("orig".into()));
        ex.properties.insert("ok".to_string(), Value::from(0));
        ex.properties.insert("bad".to_string(), Value::from(0));
        let err = expr
            .evaluate(&mut ex)
            .await
            .expect_err("NaN conversion must refuse");
        assert!(
            matches!(err, LanguageError::ConversionError { .. }),
            "expected ConversionError, got {err:?}"
        );
        assert_eq!(
            ex.input.headers.get("h"),
            Some(&Value::String("orig".into())),
            "header diff must not be applied"
        );
        assert_eq!(ex.properties.get("ok"), Some(&Value::from(0)));
        assert_eq!(ex.properties.get("bad"), Some(&Value::from(0)));
    }

    #[tokio::test]
    async fn same_value_body_assignment_writes_nothing() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_mutating_expression(r#"body = body;"#).unwrap();
        let json: Value = r#"{"a":[1,2]}"#.parse().unwrap();
        let before = json.to_string();
        let mut ex = Exchange::new(Message::new(Body::Json(json)));
        expr.evaluate(&mut ex).await.unwrap();
        match &ex.input.body {
            Body::Json(v) => assert_eq!(v.to_string(), before),
            other => panic!("body must stay Json, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn rhai_unit_assignment_on_bytes_becomes_empty() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_mutating_expression("body = ()").unwrap();
        let mut ex = Exchange::new(Message::new(Body::Bytes(Bytes::from(vec![1_u8, 2]))));
        expr.evaluate(&mut ex).await.unwrap();
        assert!(
            matches!(ex.input.body, Body::Empty),
            "unit assignment on a Bytes body must become Body::Empty, got {:?}",
            ex.input.body
        );
    }

    #[tokio::test]
    async fn rhai_unit_assignment_on_empty_is_unchanged() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_mutating_expression("body = ()").unwrap();
        let mut ex = Exchange::new(Message::default());
        expr.evaluate(&mut ex).await.unwrap();
        assert!(
            matches!(ex.input.body, Body::Empty),
            "unit assignment on an Empty body must stay Body::Empty, got {:?}",
            ex.input.body
        );
    }

    #[tokio::test]
    async fn unexecuted_assignment_is_untouched() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"properties["other"] = 1"#)
            .unwrap();
        let json: Value = r#"{"a":[1,2]}"#.parse().unwrap();
        let before = json.to_string();
        let mut ex = Exchange::new(Message::new(Body::Json(json)));
        expr.evaluate(&mut ex).await.unwrap();
        match &ex.input.body {
            Body::Json(v) => assert_eq!(v.to_string(), before),
            other => panic!("body must stay Json, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn nested_map_change_is_detected() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"properties["m"]["inner"] = 42"#)
            .unwrap();
        let map: Value = r#"{"a":[1,2]}"#.parse().unwrap();
        let mut ex = Exchange::new(Message::default());
        ex.properties.insert("m".to_string(), map);
        expr.evaluate(&mut ex).await.unwrap();
        let m = ex.properties.get("m").expect("m must remain");
        assert_eq!(m["inner"], Value::from(42));
        assert_eq!(m["a"], r#"[1,2]"#.parse::<Value>().unwrap());
    }

    #[tokio::test]
    async fn numeric_type_change_is_a_change() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"properties["n"] = 1.0; body = 1.0;"#)
            .unwrap();
        let mut ex = Exchange::new(Message::new(Body::Json(Value::from(1))));
        ex.properties.insert("n".to_string(), Value::from(1));
        expr.evaluate(&mut ex).await.unwrap();

        let prop = ex.properties.get("n").expect("n must remain");
        assert!(
            prop.as_i64().is_none() && prop.as_f64() == Some(1.0),
            "int-to-float change must be written back as 1.0, got {prop:?}"
        );
        match &ex.input.body {
            Body::Json(v) => assert!(
                v.as_i64().is_none() && v.as_f64() == Some(1.0),
                "body int-to-float change must be written back as 1.0, got {v:?}"
            ),
            other => panic!("body must be Json, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn same_value_type_preserved_assignment_writes_nothing() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"properties["n"] = 1"#)
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        let original = Value::from(1);
        ex.properties.insert("n".to_string(), original.clone());
        expr.evaluate(&mut ex).await.unwrap();
        let stored = ex.properties.get("n").expect("n must remain");
        assert_eq!(stored, &original, "same value/type must be preserved");
        assert!(stored.as_i64().is_some(), "must stay an integer");
    }

    #[tokio::test]
    async fn secret_key_never_enters_diagnostics() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(
                r#"properties["SECRET-KEY-" + headers.Authorization] = 0.0/0.0;"#,
            )
            .unwrap();
        let mut ex = Exchange::new(Message::default());
        ex.input
            .headers
            .insert("Authorization".to_string(), Value::String("tok".into()));
        let err = expr
            .evaluate(&mut ex)
            .await
            .expect_err("NaN conversion must refuse");
        match &err {
            LanguageError::ConversionError { target, .. } => {
                assert_eq!(target, "property entry", "runtime key must not leak");
            }
            other => panic!("expected ConversionError, got {other:?}"),
        }
        let dbg = format!("{err:?}");
        let disp = format!("{err}");
        let camel = to_expression_failed(err, &eval_meta());
        let camel_dbg = format!("{camel:?}");
        let camel_disp = format!("{camel}");
        for rendering in [&dbg, &disp, &camel_dbg, &camel_disp] {
            assert!(
                !rendering.contains("SECRET-KEY"),
                "runtime key leaked: {rendering}"
            );
            assert!(!rendering.contains("tok"), "token leaked: {rendering}");
        }
    }

    // ── r_gpt finding: invalid whole-container assignment rolls back ──
    //
    // A script may reassign the whole `headers`/`properties` scope variable
    // to a non-map. The transaction must refuse with a typed, payload-blind
    // error naming the GENERIC container and commit NOTHING. The pre-fix
    // fallback silently reused the pre-eval snapshot, dropping the container's
    // own mutations while still committing unrelated body/other-map changes.

    #[tokio::test]
    async fn invalid_headers_container_rolls_back_all_changes() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(
                r#"body = "changed"; properties["p"] = 1; headers = "SECRET-PAYLOAD";"#,
            )
            .unwrap();
        let mut ex = Exchange::new(Message::new("original"));
        ex.input
            .headers
            .insert("h".to_string(), Value::String("orig".into()));
        ex.properties.insert("p".to_string(), Value::from(0));

        let err = expr
            .evaluate(&mut ex)
            .await
            .expect_err("invalid headers container must refuse");

        match &err {
            LanguageError::ConversionError { target, .. } => {
                assert_eq!(target, "headers", "generic container target only");
            }
            other => panic!("expected ConversionError, got {other:?}"),
        }

        // Exact pre-step state: no body write, no property write, no header
        // loss.
        assert_eq!(ex.input.body.as_text(), Some("original"));
        assert_eq!(
            ex.input.headers.get("h"),
            Some(&Value::String("orig".into())),
            "header entry must be untouched"
        );
        assert_eq!(ex.properties.get("p"), Some(&Value::from(0)));

        // Payload-blind: no rendering may leak the invalid assignment value.
        let dbg = format!("{err:?}");
        let disp = format!("{err}");
        let camel = to_expression_failed(err, &eval_meta());
        let camel_dbg = format!("{camel:?}");
        let camel_disp = format!("{camel}");
        for rendering in [&dbg, &disp, &camel_dbg, &camel_disp] {
            assert!(
                !rendering.contains("SECRET-PAYLOAD"),
                "assigned payload leaked: {rendering}"
            );
        }
    }

    #[tokio::test]
    async fn invalid_properties_container_rolls_back_all_changes() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(
                r#"body = "changed"; headers["h"] = "changed"; properties = 0.0/0.0;"#,
            )
            .unwrap();
        let mut ex = Exchange::new(Message::new("original"));
        ex.input
            .headers
            .insert("h".to_string(), Value::String("orig".into()));
        ex.properties
            .insert("p".to_string(), Value::String("orig".into()));

        let err = expr
            .evaluate(&mut ex)
            .await
            .expect_err("invalid properties container must refuse");

        match &err {
            LanguageError::ConversionError { target, .. } => {
                assert_eq!(target, "properties", "generic container target only");
            }
            other => panic!("expected ConversionError, got {other:?}"),
        }

        assert_eq!(ex.input.body.as_text(), Some("original"));
        assert_eq!(
            ex.input.headers.get("h"),
            Some(&Value::String("orig".into()))
        );
        assert_eq!(ex.properties.get("p"), Some(&Value::String("orig".into())));

        // The container misuse is reported by type name only; the assigned
        // NaN scalar can never appear as text in any rendering.
        let dbg = format!("{err:?}");
        let disp = format!("{err}");
        let camel = to_expression_failed(err, &eval_meta());
        let camel_dbg = format!("{camel:?}");
        let camel_disp = format!("{camel}");
        for rendering in [&dbg, &disp, &camel_dbg, &camel_disp] {
            assert!(
                !rendering.contains("NaN") && !rendering.contains("nan"),
                "assigned payload leaked: {rendering}"
            );
        }
    }

    // ── rhai-json-fidelity task 1.5: engine integration + outbound refusal ──
    //
    // The shared host module is registered on every base engine, so the
    // `json value`/`json number` wrapper surface shadows the stock JSON
    // helpers. Direct outbound wrapper conversion is refused with the stable
    // labels; every scenario below runs through `RhaiLanguage`.

    /// Evaluate a read-only script on a fresh default-limits language.
    async fn eval_script(script: &str, ex: &Exchange) -> Result<Value, LanguageError> {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression(script).expect("script compiles");
        expr.evaluate(ex).await
    }

    /// Typed class of a failed evaluation.
    fn eval_err_class(err: &LanguageError) -> ExpressionErrorClass {
        err.class()
            .expect("test error must carry an evaluation class")
    }

    /// Assert a failed evaluation carries the exact `ExpressionErrorClass`.
    fn assert_class(err: &LanguageError, expected: ExpressionErrorClass, context: &str) {
        assert_eq!(eval_err_class(err), expected, "{context}: {err:?}");
    }

    /// Evaluate a script against an empty exchange and return its string.
    async fn json_script_out(script: &str) -> String {
        let ex = Exchange::new(Message::default());
        match eval_script(script, &ex)
            .await
            .expect("json script evaluates")
        {
            Value::String(s) => s,
            other => panic!("expected Value::String, got {other:?}"),
        }
    }

    fn empty_exchange() -> Exchange {
        Exchange::new(Message::default())
    }

    #[tokio::test]
    async fn json_host_helpers_win_on_expression_engine() {
        let ex = empty_exchange();
        let val = eval_script(r#"type_of(parse_json("{}"))"#, &ex)
            .await
            .expect("host parse_json runs");
        assert_eq!(val, Value::String("json value".to_string()));
    }

    #[tokio::test]
    async fn json_host_helpers_win_on_mutating_engine() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"type_of(parse_json("[]"))"#)
            .unwrap();
        let mut ex = empty_exchange();
        let val = expr.evaluate(&mut ex).await.expect("host parse_json runs");
        assert_eq!(val, Value::String("json value".to_string()));
    }

    #[tokio::test]
    async fn json_host_helpers_win_on_predicate_engine() {
        let lang = RhaiLanguage::new();
        let pred = lang
            .create_predicate(r#"type_of(parse_json("{}")) == "json value""#)
            .unwrap();
        let ex = empty_exchange();
        assert!(pred.matches(&ex).await.expect("predicate evaluates"));
    }

    #[tokio::test]
    async fn json_escaped_solidus_accepted() {
        let out = json_script_out(r#"to_json(parse_json("{\"path\":\"a\\/b\"}"))"#).await;
        assert!(out.contains(r#""path":"a/b""#), "{out}");
    }

    #[tokio::test]
    async fn json_large_magnitude_round_trips_exact() {
        let out = json_script_out(
            r#"to_json(parse_json("[18446744073709551615,123456789012345678901234567890,1e400]"))"#,
        )
        .await;
        assert_eq!(
            out,
            "[18446744073709551615,123456789012345678901234567890,1e400]"
        );
    }

    #[tokio::test]
    async fn json_integer_forms_project_decimals_wrap() {
        let ex = empty_exchange();
        let script = r#"let j = parse_json("[9223372036854775807,-0,1.0,1e2,18446744073709551615]"); [type_of(j[0]),type_of(j[1]),type_of(j[2]),type_of(j[3]),type_of(j[4])]"#;
        let val = eval_script(script, &ex).await.expect("projection runs");
        assert_eq!(
            val,
            Value::Array(vec![
                Value::String("i64".to_string()),
                Value::String("i64".to_string()),
                Value::String("json number".to_string()),
                Value::String("json number".to_string()),
                Value::String("json number".to_string()),
            ])
        );
    }

    #[tokio::test]
    async fn json_to_float_1e400_is_arithmetic() {
        let ex = empty_exchange();
        let err = eval_script(r#"parse_json("1e400").to_float()"#, &ex)
            .await
            .expect_err("non-finite to_float must fail");
        assert_class(&err, ExpressionErrorClass::Arithmetic, "to_float 1e400");
    }

    #[tokio::test]
    async fn json_authored_order_retained() {
        let out = json_script_out(r#"to_json(parse_json("{\"z\":1,\"a\":2,\"m\":3}"))"#).await;
        assert_eq!(out, r#"{"z":1,"a":2,"m":3}"#);
    }

    #[tokio::test]
    async fn json_duplicate_key_keeps_first_position_last_value() {
        let out = json_script_out(r#"to_json(parse_json("{\"b\":1,\"a\":2,\"b\":3}"))"#).await;
        assert_eq!(out, r#"{"b":3,"a":2}"#);
    }

    #[tokio::test]
    async fn json_remove_a_keeps_order() {
        let out = json_script_out(
            r#"let j = parse_json("{\"a\":1,\"b\":2,\"c\":3}"); j.remove("a"); to_json(j)"#,
        )
        .await;
        assert_eq!(out, r#"{"b":2,"c":3}"#);
    }

    #[tokio::test]
    async fn json_round_trip_equivalent_not_byte_identical() {
        let out =
            json_script_out(r#"to_json(parse_json("{ \"a\" : 1 , \"b\" : \"x\\/y\" }"))"#).await;
        assert_eq!(out, r#"{"a":1,"b":"x/y"}"#);
    }

    #[tokio::test]
    async fn json_bare_read_isolated() {
        let out = json_script_out(
            r#"let j = parse_json("{\"a\":{\"b\":1}}"); let x = j["a"]; x["b"] = 9; to_json(j)"#,
        )
        .await;
        assert!(out.contains(r#""b":1"#), "source must be isolated: {out}");
    }

    #[tokio::test]
    async fn json_type_of_stable_labels() {
        let ex = empty_exchange();
        let val = eval_script(
            r#"[type_of(parse_json("{}")), type_of(parse_json("1.5"))]"#,
            &ex,
        )
        .await
        .expect("type_of runs");
        assert_eq!(
            val,
            Value::Array(vec![
                Value::String("json value".to_string()),
                Value::String("json number".to_string()),
            ])
        );
    }

    #[tokio::test]
    async fn json_chained_dot_negative_index() {
        let out = json_script_out(
            r#"let j = parse_json("{\"a\":[{\"b\":1}]}"); j["a"][0]["b"] = 2; j.a[-1].b = 3; to_json(j)"#,
        )
        .await;
        assert_eq!(out, r#"{"a":[{"b":3}]}"#);
    }

    #[tokio::test]
    async fn json_out_of_range_index_error_array_bounds() {
        let ex = empty_exchange();
        let err = eval_script(r#"let j = parse_json("[1]"); j[5]"#, &ex)
            .await
            .expect_err("out-of-range index must fail");
        // The integration boundary (`LanguageError::EvalFailure`) carries only
        // the class: `ErrorArrayBounds` classifies as Runtime here. The exact
        // inner variant is pinned at the host layer; see the test-design-gap
        // report for the plan's `inner ErrorArrayBounds` wording.
        assert_class(&err, ExpressionErrorClass::Runtime, "out-of-range index");
    }

    #[tokio::test]
    async fn json_missing_key_versus_null() {
        let ex = empty_exchange();
        let script = r#"let j = parse_json("{\"n\":null}"); [j["n"] == (), j["m"] == (), j.contains("n"), j.contains("m"), ("m" in j)]"#;
        let val = eval_script(script, &ex).await.expect("null semantics run");
        assert_eq!(
            val,
            Value::Array(vec![
                Value::Bool(true),
                Value::Bool(true),
                Value::Bool(true),
                Value::Bool(false),
                Value::Bool(false),
            ])
        );
    }

    #[tokio::test]
    async fn json_contains_on_array_type_mismatch() {
        let ex = empty_exchange();
        let err = eval_script(r#"parse_json("[1]").contains("k")"#, &ex)
            .await
            .expect_err("contains on an array must fail");
        assert_class(&err, ExpressionErrorClass::TypeMismatch, "array contains");
    }

    #[tokio::test]
    async fn json_wrong_container_getter_type_mismatch() {
        let ex = empty_exchange();
        for script in [r#"parse_json("[1]")["x"]"#, r#"parse_json("{}")[0]"#] {
            let err = eval_script(script, &ex)
                .await
                .expect_err("wrong-container read must fail");
            assert_class(&err, ExpressionErrorClass::TypeMismatch, script);
        }
    }

    #[tokio::test]
    async fn json_push_grows_remove_returns() {
        let ex = empty_exchange();
        let script = r#"let j = parse_json("[1,2]"); j.push(3); let r = j.remove(0); to_json(j) == "[2,3]" && r == 1 && j.remove(9) == ()"#;
        let val = eval_script(script, &ex).await.expect("push/remove runs");
        assert_eq!(val, Value::Bool(true));
    }

    #[tokio::test]
    async fn json_unit_assignment_stores_null() {
        let out = json_script_out(r#"let j = parse_json("{}"); j["k"] = (); to_json(j)"#).await;
        assert!(out.contains(r#""k":null"#), "{out}");
    }

    #[tokio::test]
    async fn json_nested_setter_failure_rolls_back() {
        let out = json_script_out(
            r#"let j = parse_json("{\"a\":{\"b\":1}}"); try { j["a"]["b"] = || 1; } catch (e) {} to_json(j)"#,
        )
        .await;
        assert!(out.contains(r#""b":1"#), "rollback must hold: {out}");
    }

    #[tokio::test]
    async fn json_all_six_comparisons_refuse_type_mismatch() {
        let ex = empty_exchange();
        let wrappers = [r#"parse_json("{}")"#, r#"parse_json("1.5")"#];
        let scalars = ["2", "2.5", r#""s""#, "true"];
        let mut cases = 0_usize;
        for op in ["==", "!=", "<", ">", "<=", ">="] {
            for wrapper in wrappers {
                for scalar in scalars {
                    for script in [
                        format!("{wrapper} {op} {scalar}"),
                        format!("{scalar} {op} {wrapper}"),
                    ] {
                        let err = eval_script(&script, &ex)
                            .await
                            .expect_err("registered comparison must refuse");
                        assert_class(&err, ExpressionErrorClass::TypeMismatch, &script);
                        cases += 1;
                    }
                }
            }
            for (a, b) in [(wrappers[0], wrappers[1]), (wrappers[1], wrappers[0])] {
                let script = format!("{a} {op} {b}");
                let err = eval_script(&script, &ex)
                    .await
                    .expect_err("cross-wrapper comparison must refuse");
                assert_class(&err, ExpressionErrorClass::TypeMismatch, &script);
                cases += 1;
            }
            for wrapper in wrappers {
                let script = format!("{wrapper} {op} {wrapper}");
                let err = eval_script(&script, &ex)
                    .await
                    .expect_err("same-wrapper comparison must refuse");
                assert_class(&err, ExpressionErrorClass::TypeMismatch, &script);
                cases += 1;
            }
        }
        assert_eq!(cases, 120, "the approved contract has 120 refusal cases");
    }

    #[tokio::test]
    async fn json_null_compares_with_unit() {
        let ex = empty_exchange();
        let val = eval_script(r#"parse_json("null") == ()"#, &ex)
            .await
            .expect("unit comparison runs");
        assert_eq!(val, Value::Bool(true));
    }

    #[tokio::test]
    async fn json_native_map_serializes_sorted_nested_inline() {
        let out = json_script_out(r#"let p = parse_json("{}"); to_json(#{"b":1,"a":p})"#).await;
        assert_eq!(out, r#"{"a":{},"b":1}"#);
    }

    #[tokio::test]
    async fn json_function_and_method_forms_agree() {
        let ex = empty_exchange();
        let val = eval_script(
            r#"let j = parse_json("{\"a\":1}"); to_json(j) == j.to_json()"#,
            &ex,
        )
        .await
        .expect("both forms run");
        assert_eq!(val, Value::Bool(true));
    }

    #[tokio::test]
    async fn json_raw_utf8_no_slash_escape() {
        let out = json_script_out(r#"to_json(parse_json("{\"s\":\"café\",\"p\":\"a/b\"}"))"#).await;
        assert!(out.contains("café"), "{out}");
        assert!(out.contains("a/b"), "{out}");
        assert!(!out.contains("\\/"), "{out}");
    }

    #[tokio::test]
    async fn json_nonfinite_float_refused() {
        let ex = empty_exchange();
        let err = eval_script(r#"to_json(#{"x": 0.0/0.0})"#, &ex)
            .await
            .expect_err("non-finite float must be refused");
        assert_class(&err, ExpressionErrorClass::TypeMismatch, "non-finite float");
        let rendered = format!("{err}");
        assert!(
            !rendered.contains("NaN") && !rendered.contains("nan"),
            "no debug fallback: {rendered}"
        );
    }

    #[tokio::test]
    async fn json_unsupported_value_refused_type_mismatch() {
        let ex = empty_exchange();
        let scripts = [
            r#"fn secret_fn_name() { 1 } to_json([Fn("secret_fn_name")])"#,
            r#"fn secret_fn_name() { 1 } to_json(#{"f": Fn("secret_fn_name")})"#,
            "to_json([timestamp()])",
            r#"to_json(#{"t": timestamp()})"#,
        ];
        for script in scripts {
            let err = eval_script(script, &ex)
                .await
                .expect_err("unsupported value must be refused");
            match &err {
                LanguageError::EvalFailure { class, detail, .. } => {
                    assert_eq!(*class, ExpressionErrorClass::TypeMismatch, "{script}");
                    assert!(detail.is_none(), "{script}: detail must be redacted");
                }
                other => panic!("{script}: expected EvalFailure, got {other:?}"),
            }
            for rendering in [format!("{err}"), format!("{err:?}")] {
                assert!(
                    !rendering.contains("secret_fn_name"),
                    "{script}: value leaked: {rendering}"
                );
            }
        }
    }

    #[tokio::test]
    async fn json_to_string_and_to_debug_are_compact_json() {
        let ex = empty_exchange();
        let val = eval_script(
            r#"let a = parse_json("{\"a\":1}").to_string(); let b = parse_json("{\"a\":1}").to_debug(); a == b && a == "{\"a\":1}""#,
            &ex,
        )
        .await
        .expect("string methods run");
        assert_eq!(val, Value::Bool(true));
    }

    #[tokio::test]
    async fn json_depth_boundary() {
        let ex = empty_exchange();
        let ok = format!(
            "to_json(parse_json(\"{}{}\"))",
            "[".repeat(128),
            "]".repeat(128)
        );
        let val = eval_script(&ok, &ex).await.expect("depth 128 parses");
        assert!(matches!(val, Value::String(_)), "depth 128 must parse");

        let bad = format!(
            "to_json(parse_json(\"{}{}\"))",
            "[".repeat(129),
            "]".repeat(129)
        );
        let err = eval_script(&bad, &ex)
            .await
            .expect_err("depth 129 must fail");
        assert_class(&err, ExpressionErrorClass::Limit, "depth 129");
    }

    #[tokio::test]
    async fn json_native_container_depth_limit() {
        let ex = empty_exchange();

        let map_ok =
            r#"let m = #{}; let n = 0; while n < 127 { m = #{ "x": m }; n += 1; } to_json(m)"#;
        let val = eval_script(map_ok, &ex)
            .await
            .expect("depth-128 map serializes");
        assert!(matches!(val, Value::String(_)));
        let map_bad =
            r#"let m = #{}; let n = 0; while n < 128 { m = #{ "x": m }; n += 1; } to_json(m)"#;
        let err = eval_script(map_bad, &ex)
            .await
            .expect_err("depth-129 map must fail");
        assert_class(&err, ExpressionErrorClass::Limit, "map depth 129");

        let arr_ok = r#"let a = []; let n = 0; while n < 127 { a = [a]; n += 1; } to_json(a)"#;
        let val = eval_script(arr_ok, &ex)
            .await
            .expect("depth-128 array serializes");
        assert!(matches!(val, Value::String(_)));
        let arr_bad = r#"let a = []; let n = 0; while n < 128 { a = [a]; n += 1; } to_json(a)"#;
        let err = eval_script(arr_bad, &ex)
            .await
            .expect_err("depth-129 array must fail");
        assert_class(&err, ExpressionErrorClass::Limit, "array depth 129");
    }

    #[tokio::test]
    async fn json_mutation_depth_and_cap_rechecked() {
        let lang = RhaiLanguage::with_limits(camel_language_api::RhaiLimitsConfig {
            max_array_size: Some(2),
            ..Default::default()
        });
        let expr = lang
            .create_expression(r#"let j = parse_json("[1,2]"); j.push(3)"#)
            .unwrap();
        let ex = empty_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("push beyond the array cap must fail");
        assert_class(&err, ExpressionErrorClass::Limit, "push over cap");
    }

    #[tokio::test]
    async fn json_mutation_size_limit() {
        let lang = RhaiLanguage::with_limits(camel_language_api::RhaiLimitsConfig {
            max_string_size: Some(8),
            ..Default::default()
        });
        let expr = lang
            .create_expression(r#"let j = parse_json("{}"); j["key"] = "value";"#)
            .unwrap();
        let ex = empty_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("mutation over the string cap must fail");
        assert_class(&err, ExpressionErrorClass::Limit, "mutation size cap");
    }

    #[tokio::test]
    async fn json_self_assignment_at_cap_refused() {
        let inner = format!("{}{}", "[".repeat(127), "]".repeat(127));
        let json = format!("{{\"a\":{inner}}}");
        let escaped = json.replace('"', "\\\"");
        let script = format!("let j = parse_json(\"{escaped}\"); j[\"a\"] = j");
        let ex = empty_exchange();
        let err = eval_script(&script, &ex)
            .await
            .expect_err("self-assignment at the cap must fail");
        assert_class(&err, ExpressionErrorClass::Limit, "self-assignment");
    }

    #[tokio::test]
    async fn json_limits_read_from_calling_engine() {
        let ex = empty_exchange();
        let limited = RhaiLanguage::with_limits(camel_language_api::RhaiLimitsConfig {
            max_array_size: Some(2),
            ..Default::default()
        });
        let expr = limited
            .create_expression(r#"to_json(parse_json("[1,2,3]"))"#)
            .unwrap();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("engine cap must refuse");
        assert_class(&err, ExpressionErrorClass::Limit, "engine array cap");

        let default = RhaiLanguage::new();
        let expr = default
            .create_expression(r#"to_json(parse_json("[1,2,3]"))"#)
            .unwrap();
        assert_eq!(
            expr.evaluate(&ex).await.unwrap(),
            Value::String("[1,2,3]".to_string())
        );
    }

    #[tokio::test]
    async fn json_zero_limit_is_unlimited() {
        let lang = RhaiLanguage::with_limits(camel_language_api::RhaiLimitsConfig {
            max_array_size: Some(0),
            ..Default::default()
        });
        let ex = empty_exchange();
        let expr = lang
            .create_expression(r#"to_json(parse_json("[1,2,3]"))"#)
            .unwrap();
        assert_eq!(
            expr.evaluate(&ex).await.unwrap(),
            Value::String("[1,2,3]".to_string())
        );

        let ok = format!(
            "to_json(parse_json(\"{}{}\"))",
            "[".repeat(128),
            "]".repeat(128)
        );
        let expr = lang.create_expression(&ok).unwrap();
        assert!(matches!(
            expr.evaluate(&ex).await.unwrap(),
            Value::String(_)
        ));

        let bad = format!(
            "to_json(parse_json(\"{}{}\"))",
            "[".repeat(129),
            "]".repeat(129)
        );
        let expr = lang.create_expression(&bad).unwrap();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("depth 129 must still fail");
        assert_class(&err, ExpressionErrorClass::Limit, "zero cap depth 129");
    }

    #[tokio::test]
    async fn json_arithmetic_and_helpers_function_not_found() {
        let ex = empty_exchange();
        let scripts = [
            r#"parse_json("1.5") + 1"#,
            r#"let j = parse_json("1.5"); j += 1"#,
            r#"parse_json("{}").values()"#,
            r#"parse_json("{}").merge(#{})"#,
        ];
        for script in scripts {
            let err = eval_script(script, &ex)
                .await
                .expect_err("unavailable operation must fail");
            assert_class(&err, ExpressionErrorClass::FunctionNotFound, script);
        }
    }

    #[tokio::test]
    async fn json_iteration_runtime_error() {
        let ex = empty_exchange();
        let err = eval_script(r#"for k in parse_json("{}") {}"#, &ex)
            .await
            .expect_err("iteration must fail");
        assert_class(&err, ExpressionErrorClass::Runtime, "for iteration");
    }

    #[tokio::test]
    async fn json_setter_failure_propagates() {
        let ex = empty_exchange();
        let err = eval_script(r#"let j = parse_json("{}"); j["k"] = || 1;"#, &ex)
            .await
            .expect_err("setter failure must propagate");
        // Class discrimination matters here: an `ErrorIndexingType` (which Rhai
        // discards during index-chain write-back) would classify as Runtime,
        // so TypeMismatch proves the typed setter failure propagated.
        assert_class(&err, ExpressionErrorClass::TypeMismatch, "setter failure");
    }

    /// Guard over a non-string `parse_json` input: the call must resolve and
    /// fail with a typed `string` mismatch — never `function-not-found`
    /// (bd rc-2nx48).
    async fn assert_parse_json_type_mismatch(script: &str, actual: &str) {
        let ex = empty_exchange();
        let err = eval_script(script, &ex)
            .await
            .expect_err("non-string parse_json input must fail");
        match &err {
            LanguageError::TypeMismatch {
                expected,
                actual: got,
                position,
            } => {
                assert_eq!(expected, "string", "expected label for {script}");
                assert_eq!(got, actual, "actual label for {script}");
                assert!(position.is_some(), "position for {script}: {err:?}");
            }
            other => panic!("expected TypeMismatch for {script}, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn json_parse_json_rejects_non_string_with_typed_mismatch() {
        let cases = [
            ("parse_json(blob(3))", "blob"),
            ("parse_json(#{})", "map"),
            ("parse_json([])", "array"),
            (r#"parse_json(parse_json("{}"))"#, "json value"),
            (r#"parse_json(parse_json("1.5"))"#, "json number"),
            ("parse_json(1)", "i64"),
            ("parse_json(1.5)", "f64"),
            ("parse_json(true)", "bool"),
            ("parse_json(())", "()"),
            ("parse_json('c')", "char"),
            ("let f = || 1; parse_json(f)", "FnPtr"),
            ("parse_json(timestamp())", "Instant"),
        ];
        for (script, actual) in cases {
            assert_parse_json_type_mismatch(script, actual).await;
        }
    }

    #[tokio::test]
    async fn json_parse_json_nested_guard_position_is_line_one() {
        let ex = empty_exchange();
        let err = eval_script(r#"parse_json(parse_json("{}"))"#, &ex)
            .await
            .expect_err("nested non-string input must fail");
        match &err {
            LanguageError::TypeMismatch {
                expected,
                actual,
                position,
            } => {
                assert_eq!(expected, "string", "{err:?}");
                assert_eq!(actual, "json value", "{err:?}");
                assert_eq!(position.map(|p| p.line), Some(1), "position: {err:?}");
            }
            other => panic!("expected TypeMismatch, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn json_parse_json_guard_reports_actual_call_column() {
        let ex = empty_exchange();
        // `parse_json` starts at column 23 (1-based), not the 1:12 of the
        // `let data = parse_json(body);` reproducer.
        let script = "let x = 1; let data = parse_json(#{a:1}); data";
        let err = eval_script(script, &ex)
            .await
            .expect_err("map input must fail");
        match &err {
            LanguageError::TypeMismatch {
                expected,
                actual,
                position,
            } => {
                assert_eq!(expected, "string", "{err:?}");
                assert_eq!(actual, "map", "{err:?}");
                assert_eq!(
                    *position,
                    Some(ErrorPosition {
                        line: 1,
                        column: 23
                    }),
                    "position: {err:?}"
                );
            }
            other => panic!("expected TypeMismatch, got {other:?}"),
        }
    }

    // ── parse_json body-binding regression (bd rc-2nx48) ──
    //
    // `let data = parse_json(body); data.a` binds an eager body as a native
    // map (Json) or blob (Bytes). Before the exact-type guards the call was
    // unresolved and reported function-not-found at 1:12; it must now report
    // the typed `string` mismatch at the same position, through every engine
    // and every rendering.

    const PARSE_JSON_BODY_SCRIPT: &str = "let data = parse_json(body); data.a";
    const PARSE_JSON_BODY_BYTES: &[u8] = br#"{"a":1}"#;

    fn parse_json_json_body_exchange() -> Exchange {
        let json: Value = r#"{"a":1}"#.parse().expect("json body literal");
        Exchange::new(Message::new(Body::Json(json)))
    }

    fn parse_json_bytes_body_exchange() -> Exchange {
        Exchange::new(Message::new(Body::Bytes(Bytes::from_static(
            PARSE_JSON_BODY_BYTES,
        ))))
    }

    fn assert_parse_json_body_mismatch(err: &LanguageError, actual: &str) {
        match err {
            LanguageError::TypeMismatch {
                expected,
                actual: got,
                position,
            } => {
                assert_eq!(expected, "string", "expected label: {err:?}");
                assert_eq!(got, actual, "actual label: {err:?}");
                assert_eq!(
                    *position,
                    Some(ErrorPosition {
                        line: 1,
                        column: 12
                    }),
                    "position: {err:?}"
                );
            }
            other => {
                panic!("expected TypeMismatch with actual `{actual}` at 1:12, got {other:?}")
            }
        }
    }

    #[tokio::test]
    async fn parse_json_body_json_and_bytes_typed_mismatch_at_1_12() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression(PARSE_JSON_BODY_SCRIPT)
            .expect("expression compiles");

        for (ex, actual) in [
            (parse_json_json_body_exchange(), "map"),
            (parse_json_bytes_body_exchange(), "blob"),
        ] {
            let err = expr
                .evaluate(&ex)
                .await
                .expect_err("non-string body must fail");
            assert_parse_json_body_mismatch(&err, actual);
        }
    }

    #[tokio::test]
    async fn parse_json_body_mismatch_on_predicate_and_mutating_engines() {
        let lang = RhaiLanguage::new();

        let pred = lang
            .create_predicate(PARSE_JSON_BODY_SCRIPT)
            .expect("predicate compiles");
        for (ex, actual) in [
            (parse_json_json_body_exchange(), "map"),
            (parse_json_bytes_body_exchange(), "blob"),
        ] {
            let err = pred.matches(&ex).await.expect_err("predicate must fail");
            assert_parse_json_body_mismatch(&err, actual);
        }

        let expr = lang
            .create_mutating_expression(PARSE_JSON_BODY_SCRIPT)
            .expect("mutating expression compiles");
        for (mut ex, actual) in [
            (parse_json_json_body_exchange(), "map"),
            (parse_json_bytes_body_exchange(), "blob"),
        ] {
            let err = expr
                .evaluate(&mut ex)
                .await
                .expect_err("mutating expression must fail");
            assert_parse_json_body_mismatch(&err, actual);
        }
    }

    #[tokio::test]
    async fn parse_json_body_mismatch_redacted_through_to_expression_failed() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression(PARSE_JSON_BODY_SCRIPT)
            .expect("expression compiles");
        let ex = parse_json_bytes_body_exchange();
        let err = expr.evaluate(&ex).await.expect_err("bytes body must fail");
        assert_parse_json_body_mismatch(&err, "blob");

        let camel = to_expression_failed(err, &eval_meta());
        let rendered = format!("{camel}");
        let cause = std::error::Error::source(&camel)
            .expect("TypeMismatch must attach a redacted cause")
            .to_string();
        // The immediate cause is fully pinned: it may carry the type names and
        // nothing else, so no payload value can hide behind a fragment check.
        assert_eq!(
            cause, "Processor error: expected string, actual blob",
            "cause must be exactly the redacted type-name detail"
        );
        let chain = format!("{rendered}\n{cause}");

        // No JSON payload, structure, or blob hex fragment may leak.
        for forbidden in [
            r#""a""#,
            r#"{"a":1}"#,
            "{",
            "}",
            "7b",
            "22",
            "3a",
            "31",
            "7d",
        ] {
            assert!(
                !chain.contains(forbidden),
                "payload fragment {forbidden:?} leaked: {chain}"
            );
        }

        assert!(rendered.contains("type-mismatch"), "{rendered}");
        assert!(rendered.contains("1:12"), "{rendered}");
    }

    #[tokio::test]
    async fn parse_json_body_bytes_mutating_rollback_unchanged() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(PARSE_JSON_BODY_SCRIPT)
            .expect("mutating expression compiles");
        let mut ex = parse_json_bytes_body_exchange();
        let err = expr
            .evaluate(&mut ex)
            .await
            .expect_err("bytes body must fail");
        assert_parse_json_body_mismatch(&err, "blob");
        match &ex.input.body {
            Body::Bytes(bytes) => assert_eq!(
                bytes.as_ref(),
                PARSE_JSON_BODY_BYTES,
                "body must stay bit-identical after rollback"
            ),
            other => panic!("body must remain Body::Bytes, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn parse_json_body_stream_still_conversion_error() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_expression("parse_json(body)")
            .expect("expression compiles");
        let (ex, _handle) = stream_exchange();
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("stream body must refuse");
        assert_stream_body_conversion(&err);
        assert!(
            !matches!(&err, LanguageError::TypeMismatch { .. }),
            "stream refusal must not be reclassified: {err:?}"
        );
    }

    #[tokio::test]
    async fn parse_json_string_concat_both_orders_still_succeed() {
        let ex = empty_exchange();
        for script in [r#"parse_json("1.5") + "1""#, r#""1" + parse_json("1.5")"#] {
            let val = eval_script(script, &ex)
                .await
                .unwrap_or_else(|err| panic!("{script} must evaluate: {err:?}"));
            assert!(
                matches!(&val, Value::String(_)),
                "{script} must yield a string, got {val:?}"
            );
        }
    }

    #[tokio::test]
    async fn json_parse_error_is_parse_class_with_position() {
        let canary = "SECRET_TOKEN_XYZ";
        let script = format!(r#"parse_json("{canary}")"#);
        let ex = empty_exchange();
        let err = eval_script(&script, &ex)
            .await
            .expect_err("malformed input must fail");
        match &err {
            LanguageError::EvalFailure {
                class,
                position,
                detail,
            } => {
                assert_eq!(*class, ExpressionErrorClass::Parse);
                assert!(position.is_some(), "script call position must be set");
                assert!(detail.is_none(), "detail must be redacted");
            }
            other => panic!("expected EvalFailure, got {other:?}"),
        }
        let rendered = format!("{err}");
        assert!(!rendered.contains(canary), "secret leaked: {rendered}");
        assert!(
            !rendered.contains("line "),
            "parser line leaked: {rendered}"
        );
        assert!(
            !rendered.contains("column"),
            "parser column leaked: {rendered}"
        );
    }

    #[tokio::test]
    async fn json_inbound_u64_property_binds_json_number() {
        let mut ex = empty_exchange();
        ex.properties
            .insert("big".to_string(), Value::from(u64::MAX));

        let type_name = eval_script(r#"type_of(property("big"))"#, &ex)
            .await
            .expect("inbound u64 binds");
        assert_eq!(type_name, Value::String("json number".to_string()));

        let token = eval_script(r#"property("big").to_string()"#, &ex)
            .await
            .expect("the wrapper renders its exact token");
        assert_eq!(token, Value::String("18446744073709551615".to_string()));
    }

    #[tokio::test]
    async fn big_header_does_not_fail_unrelated_later_step() {
        let lang = RhaiLanguage::new();
        let mut ex = empty_exchange();
        ex.input
            .headers
            .insert("big".to_string(), Value::from(u64::MAX));

        let first = lang
            .create_mutating_expression(r#"headers["x"] = 1"#)
            .expect("first step compiles");
        first
            .evaluate(&mut ex)
            .await
            .expect("the big header must not fail the step");

        let second = lang
            .create_mutating_expression(r#"body = "ok""#)
            .expect("second step compiles");
        second
            .evaluate(&mut ex)
            .await
            .expect("the big header must not fail a later step");

        assert_eq!(ex.input.headers.get("big"), Some(&Value::from(u64::MAX)));
        assert_eq!(ex.input.headers.get("x"), Some(&Value::from(1)));
        assert_eq!(ex.input.body.as_text(), Some("ok"));
    }

    #[tokio::test]
    async fn json_body_u64_consistent_with_headers() {
        let mut ex = Exchange::new(Message::new(Body::Json(Value::from(u64::MAX))));
        ex.input
            .headers
            .insert("big".to_string(), Value::from(u64::MAX));

        let body_type = eval_script("type_of(body)", &ex)
            .await
            .expect("the big body binds");
        let header_type = eval_script(r#"type_of(header("big"))"#, &ex)
            .await
            .expect("the big header binds");

        // Q4 body ruling: body and headers bind uniformly.
        assert_eq!(body_type, Value::String("json number".to_string()));
        assert_eq!(header_type, Value::String("json number".to_string()));
    }

    #[tokio::test]
    async fn json_number_vs_int_comparison_refused() {
        let mut ex = empty_exchange();
        ex.input
            .headers
            .insert("big".to_string(), Value::from(u64::MAX));

        let err = eval_script(r#"header("big") == 1"#, &ex)
            .await
            .expect_err("the json number wrapper has no implicit int coercion");
        assert_class(
            &err,
            ExpressionErrorClass::TypeMismatch,
            "json number vs int",
        );
    }

    #[tokio::test]
    async fn nested_big_int_survives_sibling_mutation() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"body["b"] = 2"#)
            .expect("mutating expression compiles");
        let body = Value::Object(
            [
                ("a".to_string(), Value::from(u64::MAX)),
                ("b".to_string(), Value::from(1)),
            ]
            .into_iter()
            .collect(),
        );
        let mut ex = Exchange::new(Message::new(Body::Json(body)));

        expr.evaluate(&mut ex)
            .await
            .expect("a sibling mutation must not refuse");

        let Body::Json(v) = &ex.input.body else {
            panic!("body must stay Body::Json, got {:?}", ex.input.body);
        };
        let obj = v.as_object().expect("committed body is an object");
        assert_eq!(obj.get("a"), Some(&Value::from(u64::MAX)));
        assert_eq!(obj.get("b"), Some(&Value::from(2)));
    }

    /// Inbound conversion is now total for serde_json values (bd rc-141om): a
    /// big body and a big header both bind as the `json number` wrapper. The
    /// snapshot's body-before-header order remains defined for the
    /// forward-compat unknown-`Body`-variant arm, the only remaining inbound
    /// refusal.
    #[tokio::test]
    async fn conversion_error_precedence_body_before_header() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("body").expect("script compiles");
        let mut ex = Exchange::new(Message::new(Body::Json(Value::from(u64::MAX))));
        ex.input
            .headers
            .insert("big".to_string(), Value::from(u64::MAX));

        let value = expr
            .evaluate(&ex)
            .await
            .expect("a big body and header are both representable");
        assert_eq!(value, Value::from(u64::MAX));
        assert_eq!(
            ex.input.headers.get("big"),
            Some(&Value::from(u64::MAX)),
            "read-only eval must leave the header untouched"
        );
    }

    /// Write-back order: the mutating transaction validates header deltas
    /// before property deltas, so a refused-outbound value assigned to both
    /// surfaces reports the header target (`timestamp()` is the refused
    /// `Instant`).
    #[tokio::test]
    async fn conversion_error_precedence_header_before_property() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(
                r#"headers["big"] = timestamp(); properties["big"] = timestamp()"#,
            )
            .expect("mutating expression compiles");
        let mut ex = Exchange::new(Message::new("valid"));
        ex.input
            .headers
            .insert("old".to_string(), Value::String("h".to_string()));
        ex.properties
            .insert("old".to_string(), Value::String("p".to_string()));

        let err = expr
            .evaluate(&mut ex)
            .await
            .expect_err("timestamp must stay refused outbound");

        match err {
            LanguageError::ConversionError { target, .. } => {
                assert_eq!(target, "header entry", "header conversion must win");
            }
            other => panic!("expected ConversionError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn copied_json_number_entry_converts_exact_u64() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"properties["copy"] = property("big")"#)
            .expect("mutating expression compiles");
        let mut ex = empty_exchange();
        ex.properties
            .insert("big".to_string(), Value::from(u64::MAX));

        expr.evaluate(&mut ex)
            .await
            .expect("the copied wrapper converts back exactly");

        // The changed entry crossed the outbound converter to the exact u64
        // image; the untouched source keeps its original value handle.
        assert_eq!(ex.properties.get("copy"), Some(&Value::from(u64::MAX)));
        assert_eq!(ex.properties.get("big"), Some(&Value::from(u64::MAX)));
    }

    #[tokio::test]
    async fn json_explicit_serialization_yields_text_body() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"body = to_json(parse_json("{\"a\":1}"))"#)
            .unwrap();
        let mut ex = empty_exchange();
        expr.evaluate(&mut ex).await.unwrap();
        assert_eq!(ex.input.body.as_text(), Some(r#"{"a":1}"#));
    }

    fn epoch_ms() -> i64 {
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after the UNIX epoch");
        i64::try_from(elapsed.as_millis()).expect("epoch millis fit in i64")
    }

    #[tokio::test]
    async fn now_ms_returns_plausible_epoch_ms() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("now_ms()").unwrap();
        let ex = empty_exchange();

        let before = epoch_ms();
        let first = expr.evaluate(&ex).await.unwrap();
        let second = expr.evaluate(&ex).await.unwrap();
        let after = epoch_ms();

        // No ordering assertion: wall clock may step backward on NTP
        // adjustment. Each reading only has to land inside the window with
        // scheduling slack on both sides.
        for value in [first, second] {
            let ms = match value {
                Value::Number(n) => n.as_i64().expect("now_ms exits as i64"),
                other => panic!("now_ms must return a number, got {other:?}"),
            };
            assert!(
                (before - 50..=after + 50).contains(&ms),
                "now_ms() = {ms} outside [{}, {}]",
                before - 50,
                after + 50
            );
        }
    }

    #[tokio::test]
    async fn now_ms_storable_in_mutating_script() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["t"] = now_ms();"#)
            .unwrap();
        let mut ex = empty_exchange();
        expr.evaluate(&mut ex).await.unwrap();
        match ex.input.headers.get("t") {
            Some(Value::Number(_)) => {}
            other => panic!("now_ms must store as a number, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn timestamp_remains_refused_outbound() {
        // Regression pin: registering `now_ms` must not loosen the outbound
        // `std::time::Instant` guard in converter.rs.
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["t"] = timestamp();"#)
            .unwrap();
        let mut ex = empty_exchange();
        let err = expr
            .evaluate(&mut ex)
            .await
            .expect_err("timestamp must stay refused outbound");
        match &err {
            LanguageError::ConversionError { source_type, .. } => {
                assert_eq!(source_type, "timestamp", "{err:?}");
            }
            other => panic!("expected refused timestamp ConversionError, got {other:?}"),
        }
        assert!(
            !ex.input.headers.contains_key("t"),
            "refused timestamp must not write back"
        );
    }

    // ── 473-t2b: RhaiPredicateGroup semantics + isolation ──
    //
    // `create_predicate_group` hands back `Box<dyn PredicateGroup>`, which
    // cannot be downcast to read the test-only instrumentation. Construct the
    // concrete `RhaiPredicateGroup` directly instead: the struct fields and
    // `compile_read_only` are visible to this child module.

    /// Build a concrete group through the same two-AST compile path as
    /// [`RhaiLanguage::create_predicate_group`].
    fn rhai_group(lang: &RhaiLanguage, scripts: &[&str]) -> RhaiPredicateGroup {
        let asts = scripts
            .iter()
            .map(|script| {
                Arc::new(
                    RhaiLanguage::compile_read_only(script, &lang.limits)
                        .expect("test clause compiles"),
                )
            })
            .collect();
        RhaiPredicateGroup {
            asts,
            limits: lang.limits.clone(),
            snapshot_conversions: std::sync::atomic::AtomicUsize::new(0),
            eval_log: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    fn group_limits(max_operations: u64, execution_timeout_ms: u64) -> RhaiLimitsConfig {
        RhaiLimitsConfig {
            max_operations: Some(max_operations),
            execution_timeout_ms: Some(execution_timeout_ms),
            ..Default::default()
        }
    }

    fn group_lang(max_operations: u64, execution_timeout_ms: u64) -> RhaiLanguage {
        RhaiLanguage::with_limits(group_limits(max_operations, execution_timeout_ms))
    }

    /// A terminating busy loop that returns `false`; the iteration count is
    /// the only workload knob (no sleeps anywhere in these tests).
    fn budget_loop_script(iterations: u64) -> String {
        format!("let x = 0; while x < {iterations} {{ x += 1; }} false")
    }

    /// Workload size for the strict-branch operation-cost probes.
    const STRICT_LOOP_ITERATIONS: u64 = 100_000;

    /// Two sequential busy workloads in ONE eval: the shared-budget
    /// counterfactual (a counter shared across clauses pays for both, a
    /// per-clause counter pays for one).
    fn double_workload_script(iterations: u64) -> String {
        format!(
            "let x = 0; while x < {iterations} {{ x += 1; }} \
             let y = 0; while y < {iterations} {{ y += 1; }} false"
        )
    }

    /// Exact rhai operation count for `script`, measured over the same scope
    /// shape and eval path production uses.
    ///
    /// The probe engine runs with a non-binding limit (`u64::MAX`), so the
    /// `on_progress` callback — which rhai fires once per operation with the
    /// running total — observes every operation until the script ends
    /// naturally; its last value is the exact total. Two boundary engines then
    /// re-run the same script to confirm the count against rhai's strict
    /// `num_ops > max` comparison: `n` completes, `n - 1` trips the limit.
    fn probe_exact_op_cost(script: &str) -> u64 {
        let unbound = group_limits(u64::MAX, 60_000);
        let ast = RhaiLanguage::compile_read_only(script, &unbound).expect("probe script compiles");

        let ops = Arc::new(AtomicU64::new(0));
        let capture = Arc::clone(&ops);
        let mut engine = RhaiLanguage::create_base_engine(&unbound);
        engine.on_progress(move |count| {
            capture.store(count, Ordering::Relaxed);
            None
        });

        // Same binding shape as `exchange_with_body("x")` through
        // `eval_with_engine`: text body plus the two container variables.
        let mut scope = rhai::Scope::new();
        scope.push("body", "x");
        scope.push("headers", rhai::Map::new());
        scope.push("properties", rhai::Map::new());
        let _: rhai::Dynamic = engine
            .eval_ast_with_scope(&mut scope, &ast)
            .expect("probe workload completes");

        let n = ops.load(Ordering::Relaxed);
        assert!(n > 0, "progress callback never fired: the probe is broken");

        assert_probe_boundary(script, n, true);
        assert_probe_boundary(script, n - 1, false);
        n
    }

    /// Run `script` under `max_operations` and assert whether it completes.
    fn assert_probe_boundary(script: &str, max_operations: u64, completes: bool) {
        let limits = group_limits(max_operations, 60_000);
        let ast = RhaiLanguage::compile_read_only(script, &limits).expect("probe script compiles");
        let engine = RhaiLanguage::create_base_engine(&limits);
        let mut scope = rhai::Scope::new();
        scope.push("body", "x");
        scope.push("headers", rhai::Map::new());
        scope.push("properties", rhai::Map::new());
        let outcome = engine.eval_ast_with_scope::<rhai::Dynamic>(&mut scope, &ast);
        assert_eq!(
            outcome.is_ok(),
            completes,
            "boundary probe at max_operations={max_operations} disagreed: {outcome:?}"
        );
    }

    #[test]
    fn strict_op_probe_is_exact_and_stable() {
        let script = budget_loop_script(STRICT_LOOP_ITERATIONS);
        let first = probe_exact_op_cost(&script);
        let second = probe_exact_op_cost(&script);
        eprintln!("probe measured: n={first}");
        assert_eq!(first, second, "the probe must be deterministic across runs");
        assert!(
            first > STRICT_LOOP_ITERATIONS,
            "each loop iteration costs at least one operation: n={first}"
        );
    }

    #[test]
    fn strict_double_workload_costs_more_than_double_single_minus_margin() {
        let single = budget_loop_script(STRICT_LOOP_ITERATIONS);
        let double = double_workload_script(STRICT_LOOP_ITERATIONS);
        let n1 = probe_exact_op_cost(&single);
        let n2 = probe_exact_op_cost(&double);
        eprintln!("probe measured: n1={n1} n2={n2}");
        assert!(
            n2 > n1 + n1 / 2,
            "double workload must cost more than 1.5x the single: n1={n1} n2={n2}"
        );
        assert!(
            n2 < 3 * n1,
            "double workload must stay below 3x the single: n1={n1} n2={n2}"
        );
    }

    async fn standalone_outcome(
        lang: &RhaiLanguage,
        script: &str,
        exchange: &Exchange,
    ) -> Result<bool, LanguageError> {
        let predicate = lang.create_predicate(script).expect("test clause compiles");
        predicate.matches(exchange).await
    }

    async fn timed_standalone(
        lang: &RhaiLanguage,
        script: &str,
        exchange: &Exchange,
    ) -> (std::time::Duration, Result<bool, LanguageError>) {
        let predicate = lang.create_predicate(script).expect("test clause compiles");
        let start = std::time::Instant::now();
        let outcome = predicate.matches(exchange).await;
        (start.elapsed(), outcome)
    }

    /// Operation-limit band for the budget tests: large enough that the
    /// per-iteration operation cost is a small fraction of `(L/2, L)`.
    const GROUP_BUDGET_LIMIT: u64 = 100_000;

    /// Find the smallest loop count whose standalone run trips `limit / 2`
    /// operations, then move to roughly the middle of the `(limit/2, limit)`
    /// band so a hypothetical cumulative counter has clear margin.
    async fn calibrate_budget_loop_count(limit: u64) -> u64 {
        let tight = group_lang(limit / 2, 5_000);
        let loose = group_lang(limit, 5_000);
        let exchange = exchange_with_body("x");

        let mut low = 1_u64;
        let mut high = limit;
        while low < high {
            let mid = low + (high - low) / 2;
            let script = budget_loop_script(mid);
            match standalone_outcome(&tight, &script, &exchange).await {
                Err(err) if err.class() == Some(ExpressionErrorClass::Limit) => high = mid,
                Err(err) => {
                    panic!("budget calibration hit an unexpected failure at count {mid}: {err:?}")
                }
                Ok(_) => low = mid + 1,
            }
        }

        // `low` is the first count above the L/2 boundary. Aim at ~0.75L and
        // fall back to the boundary if the linear scale overshoots L.
        let boundary = low;
        let candidate = boundary + boundary / 2;
        let candidate_script = budget_loop_script(candidate);
        match standalone_outcome(&loose, &candidate_script, &exchange).await {
            Ok(false) => candidate,
            _ => boundary,
        }
    }

    /// Measure a seed loop and scale its iteration count to `target`.
    async fn calibrate_loop_count_for_duration(
        lang: &RhaiLanguage,
        exchange: &Exchange,
        target: std::time::Duration,
    ) -> u64 {
        const SEED: u64 = 5_000_000;
        let seed_script = budget_loop_script(SEED);
        let (seed_elapsed, seed_outcome) = timed_standalone(lang, &seed_script, exchange).await;
        assert!(
            matches!(&seed_outcome, Ok(false)),
            "seed busy loop must return false: {seed_outcome:?}"
        );
        let seed_ns = seed_elapsed.as_nanos().max(1);
        let target_ns = target.as_nanos().max(1);
        let count = u128::from(SEED) * target_ns / seed_ns;
        u64::try_from(count.max(1)).expect("calibrated iteration count fits u64")
    }

    #[tokio::test]
    async fn group_first_match_returns_first_matching_index() {
        let lang = RhaiLanguage::new();
        let group = rhai_group(
            &lang,
            &[
                r#"header("k") == "1""#,
                r#"header("k") == "2""#,
                r#"header("k") == "3""#,
            ],
        );
        let exchange = exchange_with_header("k", "2");

        assert_eq!(
            group.first_match(&exchange).await.expect("group evaluates"),
            Some(1),
            "clause 1 is the first match"
        );
        assert_eq!(
            group.eval_log(),
            vec![0, 1],
            "clause 2 must never be evaluated after the first match"
        );
    }

    #[tokio::test]
    async fn group_no_match_evaluates_every_clause() {
        let lang = RhaiLanguage::new();
        let exchange = exchange_with_body("x");

        let throwing = rhai_group(&lang, &["false", "false", "false", r#"throw "probe-last""#]);
        let err = throwing
            .first_match(&exchange)
            .await
            .expect_err("the final thrower must surface");
        assert_eq!(err.index, 3, "the thrower is clause 3");
        assert_class(&err.error, ExpressionErrorClass::Runtime, "thrown probe");
        assert_eq!(throwing.eval_log(), vec![0, 1, 2, 3]);

        let all_false = rhai_group(&lang, &["false", "false", "false"]);
        assert_eq!(
            all_false
                .first_match(&exchange)
                .await
                .expect("no thrower, no match"),
            None
        );
        assert_eq!(all_false.eval_log(), vec![0, 1, 2]);
    }

    #[tokio::test]
    async fn group_skipped_clauses_never_evaluate() {
        let lang = RhaiLanguage::new();
        let group = rhai_group(&lang, &["true", r#"throw "probe-1""#, "true"]);
        let exchange = exchange_with_body("x");

        assert_eq!(
            group
                .first_match(&exchange)
                .await
                .expect("clause 0 matches"),
            Some(0)
        );
        assert_eq!(
            group.eval_log(),
            vec![0],
            "neither the throwing clause nor the harmless clause may evaluate"
        );
    }

    #[tokio::test]
    async fn group_budget_workloads_are_validated_standalone() {
        let exchange = exchange_with_body("x");
        let count = calibrate_budget_loop_count(GROUP_BUDGET_LIMIT).await;
        let script = budget_loop_script(count);

        let loose = group_lang(GROUP_BUDGET_LIMIT, 5_000);
        match standalone_outcome(&loose, &script, &exchange).await {
            Ok(false) => {}
            other => panic!(
                "workload count {count} must succeed under L={GROUP_BUDGET_LIMIT}; got {other:?}"
            ),
        }

        let tight = group_lang(GROUP_BUDGET_LIMIT / 2, 5_000);
        match standalone_outcome(&tight, &script, &exchange).await {
            Err(err) => assert_class(&err, ExpressionErrorClass::Limit, "L/2 workload"),
            Ok(value) => panic!(
                "workload count {count} must fail under L/2={}; got Ok({value:?})",
                GROUP_BUDGET_LIMIT / 2
            ),
        }
    }

    #[tokio::test]
    async fn group_budgets_do_not_accumulate_across_clauses() {
        let exchange = exchange_with_body("x");
        let count = calibrate_budget_loop_count(GROUP_BUDGET_LIMIT).await;
        let script = budget_loop_script(count);

        // Each clause alone fits under L; if the shared engine carried one
        // cumulative operation counter, clause 1 would breach it.
        let lang = group_lang(GROUP_BUDGET_LIMIT, 5_000);
        let group = rhai_group(&lang, &[script.as_str(), script.as_str()]);
        assert_eq!(
            group
                .first_match(&exchange)
                .await
                .expect("both clauses fit their own budget"),
            None
        );
        assert_eq!(group.eval_log(), vec![0, 1]);
    }

    #[tokio::test]
    async fn group_budget_breach_is_indexed() {
        let lang = group_lang(10_000, 5_000);
        let group = rhai_group(&lang, &["false", "while true {}", r#"throw "probe-2""#]);
        let exchange = exchange_with_body("x");

        let err = group
            .first_match(&exchange)
            .await
            .expect_err("the unbounded clause must trip the operation limit");
        assert_eq!(err.index, 1, "the breach belongs to clause 1");
        assert_class(&err.error, ExpressionErrorClass::Limit, "unbounded clause");
        assert_eq!(group.eval_log(), vec![0, 1]);
    }

    #[test]
    fn group_clause_timeout_is_indexed_and_stops() {
        use std::time::{Duration, Instant};

        const TIMEOUT_MS: u64 = 100;
        const OP_LIMIT: u64 = 1_000_000_000;
        const CLEANUP_BOUND: Duration = Duration::from_secs(2);

        // One blocking thread makes the cleanup sentinel queue behind the
        // detached clause-1 workload, so observing the sentinel proves the
        // finite loop completed. An infinite loop would stall teardown.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .expect("single-blocking-thread test runtime builds");

        runtime.block_on(async {
            let exchange = exchange_with_body("x");
            // Calibration runs with a non-binding timeout so the measured
            // natural runtime is not clipped by the per-clause timeout.
            let calibration_lang = group_lang(OP_LIMIT, 60_000);
            let target = Duration::from_millis(TIMEOUT_MS * 3);
            let count =
                calibrate_loop_count_for_duration(&calibration_lang, &exchange, target).await;
            let busy = budget_loop_script(count);

            let (measured, outcome) = timed_standalone(&calibration_lang, &busy, &exchange).await;
            assert!(
                matches!(&outcome, Ok(false)),
                "calibrated workload must terminate normally: count={count}, outcome={outcome:?}"
            );
            assert!(
                measured > Duration::from_millis(TIMEOUT_MS),
                "calibrated workload must outlast the timeout: measured={measured:?}, \
                 timeout={TIMEOUT_MS}ms, count={count}"
            );
            assert!(
                measured < CLEANUP_BOUND,
                "calibrated workload must finish inside the cleanup bound: measured={measured:?}, \
                 bound={CLEANUP_BOUND:?}, count={count}"
            );

            let lang = group_lang(OP_LIMIT, TIMEOUT_MS);
            let group = rhai_group(&lang, &["false", busy.as_str(), "false"]);
            let err = group
                .first_match(&exchange)
                .await
                .expect_err("clause 1 must exceed its own timeout");
            assert_eq!(err.index, 1, "timeout must be indexed to clause 1");
            assert_class(
                &err.error,
                ExpressionErrorClass::Timeout,
                "clause 1 timeout",
            );
            assert_eq!(group.eval_log(), vec![0, 1]);

            let cleanup_start = Instant::now();
            tokio::time::timeout(CLEANUP_BOUND, tokio::task::spawn_blocking(|| ()))
                .await
                .expect("clause 1 blocking task must finish inside the cleanup bound")
                .expect("cleanup sentinel joins");
            let cleanup = cleanup_start.elapsed();
            assert!(
                cleanup <= CLEANUP_BOUND,
                "clause 1 cleanup took {cleanup:?}, bound {CLEANUP_BOUND:?}"
            );
        });
    }

    /// True when the suite runs under cargo-llvm-cov instrumentation.
    /// Verified empirically by the Task 1.1 probe (variable named in the
    /// probe evidence, rc-gb4un).
    fn running_under_instrumentation() -> bool {
        std::env::var_os("CARGO_LLVM_COV").is_some()
            || std::env::var_os("LLVM_PROFILE_FILE").is_some()
    }

    /// Instrumented-variant workload size: a few ms of normal runtime, an
    /// order of magnitude of headroom under instrumentation against the
    /// 200ms per-clause timeout. Fixed iterations are NOT fixed runtime —
    /// a throttled runner can still miss the deadline; see design.md
    /// (instrumented-timing-test) for the residual-risk statement.
    const SEMANTIC_LOOP_COUNT: u64 = 20_000;

    #[tokio::test]
    async fn group_timeouts_are_independent_per_clause() {
        const TIMEOUT_MS: u64 = 200;
        const OP_LIMIT: u64 = 1_000_000_000;

        let exchange = exchange_with_body("x");
        let lang = group_lang(OP_LIMIT, TIMEOUT_MS);

        if running_under_instrumentation() {
            eprintln!("branch=semantic-instrumented");
            let script = budget_loop_script(SEMANTIC_LOOP_COUNT);
            let group = rhai_group(&lang, &[script.as_str(), script.as_str()]);
            assert_eq!(
                group
                    .first_match(&exchange)
                    .await
                    .expect("per-clause timeouts must let both clauses complete",),
                None,
                "no clause may be cut under per-clause timeouts",
            );
            assert_eq!(
                group.eval_log(),
                vec![0, 1],
                "both clauses evaluated in order"
            );
            return;
        }

        eprintln!("branch=strict");
        let workload = budget_loop_script(STRICT_LOOP_ITERATIONS);
        let n1 = probe_exact_op_cost(&workload);
        let double_workload = double_workload_script(STRICT_LOOP_ITERATIONS);
        let n2 = probe_exact_op_cost(&double_workload);
        let budget = n1 + n1 / 2;
        eprintln!(
            "strict measured: single_ops={n1} double_ops={n2} budget={budget} per_iteration={}",
            n1 / STRICT_LOOP_ITERATIONS
        );

        // Per-clause counters: each clause pays `n1`, which fits `budget`, so
        // both clauses complete. A shared counter would reach `n2 > budget`
        // and cut the pair after the first clause.
        let group = rhai_group(
            &group_lang(budget, 5_000),
            &[workload.as_str(), workload.as_str()],
        );
        assert_eq!(
            group
                .first_match(&exchange)
                .await
                .expect("per-clause budgets must let both clauses complete",),
            None,
            "no clause may be cut under per-clause budgets: each clause costs \
             single_ops={n1} < budget={budget}; a shared budget would reach \
             double_ops={n2} > budget"
        );
        assert_eq!(
            group.eval_log(),
            vec![0, 1],
            "both clauses evaluated in order"
        );

        // Shared-budget counterfactual: one eval, one counter, one budget.
        let shared = rhai_group(&group_lang(budget, 5_000), &[double_workload.as_str()]);
        let err = shared.first_match(&exchange).await.expect_err(&format!(
            "one eval paying double_ops={n2} must trip the shared budget={budget}"
        ));
        assert_eq!(err.index, 0, "the breached eval is clause 0");
        assert_class(
            &err.error,
            ExpressionErrorClass::Limit,
            "shared-budget counterfactual: one eval, one counter, one budget",
        );
    }

    /// No constructible pre-loop refusal fixture remains after rc-141om: the
    /// group snapshot binds a big header as the `json number` wrapper, so the
    /// loop runs and clause 0 matches.
    #[tokio::test]
    async fn group_conversion_failure_is_indexed_to_clause_zero() {
        let lang = RhaiLanguage::new();
        let group = rhai_group(&lang, &["true", "true"]);
        let mut exchange = Exchange::new(Message::new("valid"));
        exchange
            .input
            .headers
            .insert("big".to_string(), Value::from(u64::MAX));

        assert_eq!(
            group
                .first_match(&exchange)
                .await
                .expect("the group snapshot binds json numbers"),
            Some(0),
            "clause 0 matches; there is no pre-loop refusal"
        );
        assert_eq!(group.eval_log(), vec![0]);
    }

    #[tokio::test]
    async fn group_stream_marker_body_falls_back_to_per_clause_conversion() {
        let lang = RhaiLanguage::new();
        let (exchange, handle) = stream_exchange();

        // Each clause gets a fresh marker. Sharing one marker would count the
        // per-clause clone as a materializing read and refuse clause 0, so
        // `Ok(Some(1))` proves the per-clause conversion fallback.
        let group = rhai_group(&lang, &["false", r#"type_of(body) == "StreamBodyRef""#]);
        assert_eq!(
            group
                .first_match(&exchange)
                .await
                .expect("a non-materializing marker read must not refuse"),
            Some(1)
        );
        assert_eq!(group.eval_log(), vec![0, 1]);
        assert_body_still_stream(&exchange, &handle);

        // A clause that materializes the marker is refused with the typed
        // Body::Stream conversion, indexed to that clause, and the stream
        // handle stays bit-identical and unconsumed (sequential-path parity).
        let refusing = rhai_group(&lang, &["false", "let x = body; true"]);
        let err = refusing
            .first_match(&exchange)
            .await
            .expect_err("a materializing read must refuse");
        assert_eq!(err.index, 1, "the materializing clause is clause 1");
        assert_stream_body_conversion(&err.error);
        assert_eq!(refusing.eval_log(), vec![0, 1]);
        assert_body_still_stream(&exchange, &handle);
    }

    #[tokio::test]
    async fn group_snapshot_and_engine_are_per_call_not_per_clause() {
        let lang = RhaiLanguage::new();
        let group = rhai_group(&lang, &["false", "false", "false", "false"]);
        let exchange = exchange_with_body("payload");

        assert_eq!(
            group.first_match(&exchange).await.expect("no-match group"),
            None
        );
        assert_eq!(
            group.snapshot_conversions(),
            1,
            "one body snapshot conversion per first_match call, not per clause"
        );
        assert_eq!(group.eval_log(), vec![0, 1, 2, 3]);

        // Per call, not per instance: a second call converts once more.
        assert_eq!(
            group.first_match(&exchange).await.expect("second call"),
            None
        );
        assert_eq!(group.snapshot_conversions(), 2);

        // The counter tracks real conversions, not a manual marker: a stream
        // body legitimately converts once per clause, so the same clause
        // count yields one conversion per clause. Together with the eager
        // `== 1` above this is vacuity-proof: a per-clause reconversion on the
        // eager path pushes that count above 1, and removing either counting
        // site breaks this assertion.
        let stream_group = rhai_group(&lang, &["false", "false", "false", "false"]);
        let (stream_ex, _handle) = stream_exchange();
        assert_eq!(
            stream_group
                .first_match(&stream_ex)
                .await
                .expect("stream no-match group"),
            None
        );
        assert_eq!(
            stream_group.snapshot_conversions(),
            4,
            "stream bodies convert once per clause; the counter must track that"
        );
        assert_eq!(stream_group.eval_log(), vec![0, 1, 2, 3]);
    }

    #[tokio::test]
    async fn group_scope_does_not_leak_between_clauses() {
        let lang = RhaiLanguage::new();
        let exchange = exchange_with_body("x");

        // Clause 0 declares a local and returns false. If the clause loop
        // reused one rhai `Scope`, `leak_probe` would stay bound and clause 1
        // would match (`Some(1)`). A fresh scope per evaluation leaves the
        // identifier unbound, so clause 1 must fail at eval time.
        let group = rhai_group(&lang, &["let leak_probe = 1; false", "leak_probe == 1"]);

        let err = group
            .first_match(&exchange)
            .await
            .expect_err("clause 0's local must not leak into clause 1");
        assert_eq!(err.index, 1, "the unbound identifier belongs to clause 1");
        assert_class(
            &err.error,
            ExpressionErrorClass::Runtime,
            "unbound clause-1 variable",
        );
        assert_eq!(
            group.eval_log(),
            vec![0, 1],
            "clause 0 returned false, so clause 1 must run and fail"
        );
    }

    #[tokio::test]
    async fn group_rejects_non_boolean_predicate_like_create_predicate() {
        let lang = RhaiLanguage::new();
        let exchange = exchange_with_body("x");

        let sequential = lang
            .create_predicate(r#""false""#)
            .expect("predicate compiles");
        let sequential_err = sequential
            .matches(&exchange)
            .await
            .expect_err("sequential path rejects a non-bool");

        let group = rhai_group(&lang, &[r#""false""#]);
        let group_err = group
            .first_match(&exchange)
            .await
            .expect_err("group path rejects a non-bool");
        assert_eq!(group_err.index, 0);
        assert_eq!(
            group_err.error.class(),
            sequential_err.class(),
            "group and create_predicate must report the same strict-bool class"
        );
        assert!(
            matches!(&group_err.error, LanguageError::TypeMismatch { .. }),
            "non-bool clause must stay a TypeMismatch: {:?}",
            group_err.error
        );
        assert_class(
            &group_err.error,
            ExpressionErrorClass::TypeMismatch,
            "non-bool clause",
        );
    }

    #[test]
    fn group_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<RhaiPredicateGroup>();
    }

    // ── rhai-limit-errors task 1.2: limit details name limit and bound ──
    //
    // Every limit-class `EvalFailure.detail` must be exactly
    // `<limit-name> <bound> exceeded` with lowercase-kebab names matching the
    // `RhaiLimitsConfig` keys. Scripted tests assert BOTH the exact detail
    // string AND the `Limit` class; raw engine label text and script operands
    // never appear in any detail.

    /// Assert a failed evaluation is a `Limit`-class `EvalFailure` with the
    /// exact contracted detail string.
    fn assert_limit_detail(err: &LanguageError, expected: &str) {
        match err {
            LanguageError::EvalFailure { class, detail, .. } => {
                assert_eq!(
                    *class,
                    ExpressionErrorClass::Limit,
                    "expected Limit class, got: {err:?}"
                );
                assert_eq!(
                    detail.as_deref(),
                    Some(expected),
                    "expected exact limit detail {expected:?}, got: {err:?}"
                );
            }
            other => panic!("expected EvalFailure, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn limit_detail_names_operations_with_custom_bound() {
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_operations: Some(500),
            ..Default::default()
        });
        let expr = lang
            .create_expression("let x = 0; loop { x += 1; if x > 1000 { break; } } x")
            .expect("compile");
        let ex = exchange_with_body("test");
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("must trip the operations limit");
        assert_limit_detail(&err, "max-operations 500 exceeded");
    }

    #[tokio::test]
    async fn limit_detail_names_string_size_with_custom_bound() {
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_string_size: Some(64),
            ..Default::default()
        });
        let expr = lang
            .create_expression(
                r#"let s = ""; loop { s = s + "aaaaaaaaaaaaaaaaaaaa"; if s.len() > 200 { break; } } s"#,
            )
            .expect("compile");
        let ex = exchange_with_body("test");
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("must trip the string-size limit");
        assert_limit_detail(&err, "max-string-size 64 exceeded");
    }

    #[tokio::test]
    async fn limit_detail_names_array_size_with_custom_bound() {
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_array_size: Some(50),
            ..Default::default()
        });
        let expr = lang
            .create_expression("let a = []; loop { a.push(1); if a.len() > 200 { break; } } a")
            .expect("compile");
        let ex = exchange_with_body("test");
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("must trip the array-size limit");
        assert_limit_detail(&err, "max-array-size 50 exceeded");
    }

    #[tokio::test]
    async fn limit_detail_names_map_size_with_custom_bound() {
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_map_size: Some(50),
            ..Default::default()
        });
        let expr = lang
            .create_expression(
                "let m = #{}; loop { let k = m.len().to_string(); m[k] = 1; if m.len() > 200 { \
                 break; } } m",
            )
            .expect("compile");
        let ex = exchange_with_body("test");
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("must trip the map-size limit");
        assert_limit_detail(&err, "max-map-size 50 exceeded");
    }

    #[tokio::test]
    async fn limit_detail_names_call_levels_with_custom_bound() {
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_call_levels: Some(8),
            ..Default::default()
        });
        let expr = lang
            .create_expression("fn f() { f() } f()")
            .expect("compile");
        let ex = exchange_with_body("test");
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("must trip the call-levels limit");
        assert_limit_detail(&err, "max-call-levels 8 exceeded");
    }

    #[tokio::test]
    async fn limit_detail_shows_default_operations_bound() {
        let lang = RhaiLanguage::new();
        let expr = lang.create_expression("loop {}").expect("compile");
        let ex = exchange_with_body("test");
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("must trip the default operations limit");
        // The runtime default bound (100_000) must appear verbatim. The
        // existing green test_rhai_infinite_loop_trips_max_operations proves
        // the 100_000 ops budget trips before the 5 s default timeout at
        // opt-level 2, so this detail is deterministic.
        assert_limit_detail(&err, "max-operations 100000 exceeded");
    }

    #[test]
    fn data_too_large_detail_maps_known_labels_exactly() {
        let limits = super::resolve_rhai_limits(&RhaiLimitsConfig {
            max_string_size: Some(64),
            max_array_size: Some(50),
            max_map_size: Some(77),
            ..Default::default()
        });
        for (label, expected) in [
            ("Length of string", "max-string-size 64 exceeded"),
            ("Size of array/BLOB", "max-array-size 50 exceeded"),
            ("Size of BLOB", "max-array-size 50 exceeded"),
            ("Size of object map", "max-map-size 77 exceeded"),
        ] {
            let error =
                rhai::EvalAltResult::ErrorDataTooLarge(label.to_string(), rhai::Position::NONE);
            let err = super::map_eval_alt(&error, &limits);
            match &err {
                LanguageError::EvalFailure { class, detail, .. } => {
                    assert_eq!(
                        *class,
                        ExpressionErrorClass::Limit,
                        "{label}: expected Limit class, got: {err:?}"
                    );
                    assert_eq!(
                        detail.as_deref(),
                        Some(expected),
                        "{label}: expected exact detail {expected:?}, got: {err:?}"
                    );
                }
                other => panic!("{label}: expected EvalFailure, got {other:?}"),
            }
        }
    }

    #[test]
    fn data_too_large_detail_unknown_label_and_defensive_variants_stay_name_only() {
        let limits = super::resolve_rhai_limits(&RhaiLimitsConfig::default());

        // An unrecognized label that contains BOTH category keywords must stay
        // name-only: neither keyword nor the raw label may render.
        let unknown = rhai::EvalAltResult::ErrorDataTooLarge(
            "unrecognized string-map SENTINEL_xyzzy".to_string(),
            rhai::Position::NONE,
        );
        let err = super::map_eval_alt(&unknown, &limits);
        match &err {
            LanguageError::EvalFailure { class, detail, .. } => {
                assert_eq!(
                    *class,
                    ExpressionErrorClass::Limit,
                    "expected Limit class, got: {err:?}"
                );
                assert_eq!(
                    detail.as_deref(),
                    Some("data-size limit exceeded"),
                    "unknown label must stay name-only, got: {err:?}"
                );
            }
            other => panic!("expected EvalFailure, got {other:?}"),
        }
        let rendered = format!("{err:?}");
        assert!(
            !rendered.contains("SENTINEL_xyzzy"),
            "raw label leaked: {rendered}"
        );
        assert!(
            !rendered.contains("unrecognized"),
            "raw label leaked: {rendered}"
        );

        // Defensive variants (rare engine emissions) keep name-only details.
        for (error, expected) in [
            (
                rhai::EvalAltResult::ErrorTooManyVariables(rhai::Position::NONE),
                "max-variables exceeded",
            ),
            (
                rhai::EvalAltResult::ErrorTooManyModules(rhai::Position::NONE),
                "max-modules exceeded",
            ),
        ] {
            let err = super::map_eval_alt(&error, &limits);
            match &err {
                LanguageError::EvalFailure { class, detail, .. } => {
                    assert_eq!(
                        *class,
                        ExpressionErrorClass::Limit,
                        "expected Limit class, got: {err:?}"
                    );
                    assert_eq!(
                        detail.as_deref(),
                        Some(expected),
                        "expected exact detail {expected:?}, got: {err:?}"
                    );
                }
                other => panic!("expected EvalFailure, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn limit_detail_stays_operand_free_on_map_trip() {
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_map_size: Some(50),
            ..Default::default()
        });
        let expr = lang
            .create_expression(
                "let m = #{}; loop { let k = \"SECRET_value_\" + m.len().to_string(); m[k] = 1; \
                 if m.len() > 200 { break; } } m",
            )
            .expect("compile");
        let ex = exchange_with_body("test");
        let err = expr
            .evaluate(&ex)
            .await
            .expect_err("must trip the map-size limit");
        assert_limit_detail(&err, "max-map-size 50 exceeded");
        let rendered = format!("{err:?}");
        assert!(
            !rendered.contains("SECRET_value_"),
            "runtime key leaked into the error: {rendered}"
        );
    }

    // ── rhai-limit-errors task 1.3: timeout detail names resolved bound ──
    //
    // The tokio `Elapsed` mapping must keep the `Timeout` class and carry the
    // exact detail `execution-timeout {ms}ms exceeded`, where `{ms}` is the
    // RESOLVED `execution_timeout_ms` (custom value here).
    // default timeout detail is untested; no spec scenario requires it.
    // The timeout does NOT cancel the
    // `spawn_blocking` worker: the loop keeps burning CPU in the background
    // until the ops budget stops it — expected, same as the existing timeout
    // tests; do not add sleeps.

    /// Assert a failed evaluation is a `Timeout`-class `EvalFailure` with the
    /// exact contracted detail string.
    fn assert_timeout_detail(err: &LanguageError, expected: &str) {
        match err {
            LanguageError::EvalFailure { class, detail, .. } => {
                assert_eq!(
                    *class,
                    ExpressionErrorClass::Timeout,
                    "expected Timeout class, got: {err:?}"
                );
                assert_eq!(
                    detail.as_deref(),
                    Some(expected),
                    "expected exact timeout detail {expected:?}, got: {err:?}"
                );
            }
            other => panic!("expected EvalFailure, got: {other:?}"),
        }
    }

    /// Ops limit high enough that the 50 ms timeout deterministically wins
    /// (rhai runs at opt-level 2 in tests).
    fn timeout_detail_limits() -> RhaiLimitsConfig {
        RhaiLimitsConfig {
            max_operations: Some(500_000_000),
            execution_timeout_ms: Some(50),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn timeout_detail_names_custom_bound_expression() {
        let lang = RhaiLanguage::with_limits(timeout_detail_limits());
        let expr = lang.create_expression("loop {}").expect("compile");
        let ex = exchange_with_body("test");
        let err = expr.evaluate(&ex).await.expect_err("timeout must fire");
        assert_timeout_detail(&err, "execution-timeout 50ms exceeded");
    }

    #[tokio::test]
    async fn timeout_detail_names_custom_bound_predicate() {
        let lang = RhaiLanguage::with_limits(timeout_detail_limits());
        let pred = lang.create_predicate("loop {}").expect("compile");
        let ex = exchange_with_body("test");
        let err = pred.matches(&ex).await.expect_err("timeout must fire");
        assert_timeout_detail(&err, "execution-timeout 50ms exceeded");
    }

    #[tokio::test]
    async fn timeout_detail_names_custom_bound_group_first_match() {
        let lang = RhaiLanguage::with_limits(timeout_detail_limits());
        let group = lang
            .create_predicate_group(&["loop {}", "true"])
            .expect("compile")
            .expect("two clauses compile to a group");
        let ex = exchange_with_body("test");
        let err = group
            .first_match(&ex)
            .await
            .expect_err("timeout must fire on clause 0");
        assert_eq!(
            err.index, 0,
            "group must fail on the first clause, never reach \"true\""
        );
        // The detail must survive the per-clause `IndexedPredicateError` wrap.
        assert_timeout_detail(&err.error, "execution-timeout 50ms exceeded");
    }

    #[tokio::test]
    async fn timeout_detail_names_custom_bound_mutating() {
        let lang = RhaiLanguage::with_limits(timeout_detail_limits());
        let expr = lang.create_mutating_expression("loop {}").expect("compile");
        let mut ex = exchange_with_body("test");
        let err = expr.evaluate(&mut ex).await.expect_err("timeout must fire");
        assert_timeout_detail(&err, "execution-timeout 50ms exceeded");
    }

    // ── rhai-limit-errors task 1.4: compile-time depth reason names both limits ──
    //
    // An `ExprTooDeep` ParseError must carry the exact reason
    // `max-expression-depth {d} or max-function-expression-depth {f} exceeded`
    // (RESOLVED values of both settings — rhai cannot identify which one
    // tripped, so the string lists candidates; it does NOT claim both tripped).
    // Other parse errors keep rhai's own text; the error stays a
    // `LanguageError::ParseError`.

    /// Assert a failed compile is a `ParseError` with the exact contracted
    /// reason string.
    fn assert_depth_reason(err: &LanguageError, expected: &str) {
        match err {
            LanguageError::ParseError { reason, .. } => {
                assert_eq!(
                    reason, expected,
                    "expected exact depth reason {expected:?}, got: {err:?}"
                );
            }
            other => panic!("expected ParseError, got: {other:?}"),
        }
    }

    #[test]
    fn depth_error_reason_names_top_level_depth_custom_bound() {
        // Function depth stays at its default (32): non-binding for this
        // top-level script.
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_expression_depth: Some(4),
            ..Default::default()
        });
        let Err(err) = lang.create_expression("let x = (((((((1)))))); x") else {
            panic!("nesting depth 8 over the bound of 4 must fail at parse time");
        };
        assert_depth_reason(
            &err,
            "max-expression-depth 4 or max-function-expression-depth 32 exceeded",
        );
    }

    #[test]
    fn depth_error_reason_names_function_depth_custom_bound() {
        // Top-level depth stays at its default (64): the function BODY trips
        // the function depth setting at parse time; the top-level statement
        // stays shallow.
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_function_expression_depth: Some(3),
            ..Default::default()
        });
        let Err(err) = lang.create_expression("fn f() { let x = (((((1))))); x } f()") else {
            panic!("function-body nesting depth over the bound of 3 must fail at parse time");
        };
        assert_depth_reason(
            &err,
            "max-expression-depth 64 or max-function-expression-depth 3 exceeded",
        );
    }

    #[test]
    fn depth_error_reason_applies_on_mutating_path() {
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_expression_depth: Some(4),
            ..Default::default()
        });
        let Err(err) = lang.create_mutating_expression("let x = (((((((1)))))); body = x;") else {
            panic!("nesting depth 8 over the bound of 4 must fail at parse time");
        };
        assert_depth_reason(
            &err,
            "max-expression-depth 4 or max-function-expression-depth 32 exceeded",
        );
    }

    // ── rhai-parse-literal-size-bound task 1.1: parse-time LiteralTooLarge reasons name the configured bound ──
    //
    // Recognized parse-time `LiteralTooLarge` labels map to the contracted
    // `<limit-name> {resolved bound} exceeded` shape (the engine label is used
    // for classification only and never rendered); an unrecognized label keeps
    // rhai's own Display text verbatim.

    #[test]
    fn array_literal_parse_error_names_custom_max_array_size() {
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_array_size: Some(4),
            ..Default::default()
        });
        let Err(err) = lang.create_expression("[1, 2, 3, 4, 5]") else {
            panic!("array literal over the bound of 4 must fail at parse time");
        };
        match &err {
            LanguageError::ParseError { reason, .. } => assert_eq!(
                reason, "max-array-size 4 exceeded",
                "expected exact parse reason, got: {err:?}"
            ),
            other => panic!("expected ParseError, got: {other:?}"),
        }
    }

    #[test]
    fn map_literal_parse_error_names_custom_max_map_size() {
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_map_size: Some(3),
            ..Default::default()
        });
        let Err(err) = lang.create_expression("#{a: 1, b: 2, c: 3, d: 4}") else {
            panic!("map literal over the bound of 3 must fail at parse time");
        };
        match &err {
            LanguageError::ParseError { reason, .. } => assert_eq!(
                reason, "max-map-size 3 exceeded",
                "expected exact parse reason, got: {err:?}"
            ),
            other => panic!("expected ParseError, got: {other:?}"),
        }
    }

    #[test]
    fn string_literal_parse_error_names_custom_max_string_size() {
        let lang = RhaiLanguage::with_limits(RhaiLimitsConfig {
            max_string_size: Some(8),
            ..Default::default()
        });
        let Err(err) = lang.create_expression("\"abcdefghi\"") else {
            panic!("nine-byte string literal over the bound of 8 must fail at parse time");
        };
        match &err {
            LanguageError::ParseError { reason, .. } => assert_eq!(
                reason, "max-string-size 8 exceeded",
                "expected exact parse reason, got: {err:?}"
            ),
            other => panic!("expected ParseError, got: {other:?}"),
        }
    }

    #[test]
    fn parse_literal_too_large_unknown_label_keeps_rhai_text() {
        let e = rhai::ParseError(
            Box::new(rhai::ParseErrorType::LiteralTooLarge(
                "Size of weird literal".to_string(),
                7,
            )),
            rhai::Position::NONE,
        );
        let err = super::compile_error_to_parse_error(&e, "script", &RhaiLimitsConfig::default());
        match &err {
            LanguageError::ParseError { reason, .. } => assert_eq!(
                reason, "Size of weird literal exceeds the maximum limit (7)",
                "unknown label must keep rhai's Display text verbatim, got: {err:?}"
            ),
            other => panic!("expected ParseError, got: {other:?}"),
        }
    }

    #[test]
    fn array_literal_parse_error_names_default_bound_when_unconfigured() {
        let lang = RhaiLanguage::new();
        let script = format!("[{}]", "1, ".repeat(10_000) + "1");
        let Err(err) = lang.create_expression(&script) else {
            panic!("array literal over the default bound of 10000 must fail at parse time");
        };
        match &err {
            LanguageError::ParseError { reason, .. } => assert_eq!(
                reason, "max-array-size 10000 exceeded",
                "expected exact parse reason naming the resolved default bound, got: {err:?}"
            ),
            other => panic!("expected ParseError, got: {other:?}"),
        }
    }

    // ── rhai-lazy-property-binding task 1.1: surface regression guards ──
    //
    // These four guards pin behavior that the lazy-property-binding change
    // must not move. They run green on the unmodified tree.

    /// Build the guard fixture: 40 chunks (`c0`..`c39`) × 128 integer keys
    /// (`k0`..`k127`) = 5120 leaves.
    fn large_property_fixture() -> Value {
        let mut big = serde_json::Map::new();
        for chunk_index in 0..40_u64 {
            let mut chunk = serde_json::Map::new();
            for key_index in 0..128_u64 {
                chunk.insert(
                    format!("k{key_index}"),
                    Value::from(chunk_index * 128 + key_index),
                );
            }
            big.insert(format!("c{chunk_index}"), Value::Object(chunk));
        }
        Value::Object(big)
    }

    fn chunk_mut<'a>(big: &'a mut Value, chunk: &str) -> &'a mut serde_json::Map<String, Value> {
        big.as_object_mut()
            .and_then(|obj| obj.get_mut(chunk))
            .and_then(Value::as_object_mut)
            .expect("fixture chunk is an object")
    }

    fn exchange_with_large_property(big: Value) -> Exchange {
        let mut ex = Exchange::new(Message::default());
        ex.set_property("big", big);
        ex
    }

    #[tokio::test]
    async fn large_property_chunk_read_returns_native_map() {
        let lang = RhaiLanguage::new();
        let ex = exchange_with_large_property(large_property_fixture());
        let expr = lang
            .create_expression(
                r#"properties.big["c0"].len() == 128 && type_of(properties.big) == "map""#,
            )
            .expect("read-only expression compiles");
        let val = expr
            .evaluate(&ex)
            .await
            .expect("large property read evaluates");
        assert_eq!(val, Value::Bool(true));
    }

    #[tokio::test]
    async fn large_property_write_back_still_lands() {
        let lang = RhaiLanguage::new();
        let original = large_property_fixture();
        let mut expected = original.clone();
        chunk_mut(&mut expected, "c3").insert("k5".to_string(), Value::from(999));

        let mut ex = exchange_with_large_property(original);
        let expr = lang
            .create_mutating_expression(r#"properties.big["c3"]["k5"] = 999;"#)
            .expect("mutating script compiles");
        expr.evaluate(&mut ex)
            .await
            .expect("mutating script evaluates");

        assert_eq!(
            ex.properties.get("big"),
            Some(&expected),
            "only big.c3.k5 may change; all other 5119 leaves must stay bit-identical"
        );
    }

    #[tokio::test]
    async fn big_integer_json_fidelity_preserved_on_large_property() {
        let lang = RhaiLanguage::new();
        let mut big = large_property_fixture();
        chunk_mut(&mut big, "c0").insert("big_num".to_string(), Value::from(u64::MAX));
        let ex = exchange_with_large_property(big);

        let expr = lang
            .create_expression(
                r#"type_of(properties.big["c0"]["big_num"]) == "json number" && properties.big["c0"]["big_num"].to_string() == "18446744073709551615""#,
            )
            .expect("read-only expression compiles");
        let val = expr
            .evaluate(&ex)
            .await
            .expect("big integer read evaluates without coercion");
        assert_eq!(val, Value::Bool(true));
    }

    #[tokio::test]
    async fn read_only_surface_guard_still_rejects_property_mutation() {
        let lang = RhaiLanguage::new();
        for script in [r#"properties.x = 1"#, r#"set_property("k", 1)"#] {
            let Err(err) = lang.create_expression(script) else {
                panic!("read-only property mutation must be rejected at create time: {script}");
            };
            assert!(
                matches!(&err, LanguageError::ParseError { reason, .. } if reason.contains("script:")),
                "expected ParseError mentioning `script:`, got: {err:?}"
            );
        }
    }

    // ── rhai-lazy-property-binding task 1.2: native leaf comparison ──

    /// A flat property object of 10,000 scalar leaves (`k0`..`k9999`).
    fn wide_property_fixture() -> Value {
        let mut big = serde_json::Map::new();
        for key_index in 0..10_000_u64 {
            big.insert(format!("k{key_index}"), Value::from(key_index));
        }
        Value::Object(big)
    }

    #[test]
    fn write_back_diff_never_evaluates_script_code() {
        let limits = RhaiLimitsConfig::default();
        let engine = RhaiLanguage::create_base_engine(&limits);
        let ast = engine
            .compile("properties.big.k0 = 42;")
            .expect("mutating script compiles");
        let plan = BindingPlan::compute(&ast);

        let original = wide_property_fixture();
        let mut properties = std::collections::HashMap::new();
        properties.insert("big".to_string(), original.clone());

        let empty_headers = std::sync::Arc::new(std::collections::HashMap::new());
        let properties_arc = std::sync::Arc::new(properties.clone());

        let before = crate::transaction::diff_engine_evals();
        let outcome = commit_deltas(
            RhaiLanguage::eval_mut_sync(
                &ast,
                &plan,
                &limits,
                &camel_language_api::Body::Text("body".to_string()),
                &empty_headers,
                &properties_arc,
                &super::TestGate::disabled(),
            ),
            &empty_headers,
            &properties,
        );
        let delta = crate::transaction::diff_engine_evals() - before;

        let (_result, _body_change, _headers, out_properties) =
            outcome.expect("mutating evaluation succeeds");
        assert_eq!(
            delta, 0,
            "the write-back diff must not evaluate script code"
        );

        let mut expected = original;
        expected
            .as_object_mut()
            .expect("fixture is an object")
            .insert("k0".to_string(), Value::from(42_u64));
        assert_eq!(
            out_properties.get("big"),
            Some(&expected),
            "only k0 may change; k1..k9999 must stay untouched"
        );
    }

    // ── rhai-lazy-property-binding task 1.4: node-visit and copy bounds ──

    /// Scalar leaf keys of the JSON body object.
    const FIXTURE_BODY_KEYS: usize = 2;
    /// Scalar header entries.
    const FIXTURE_HEADER_KEYS: usize = 3;
    /// Scalar leaves of the small property object the mutating script edits.
    const FIXTURE_SMALL_PROP_KEYS: usize = 2;
    /// Chunks (and scalar leaves per chunk) of the large property object.
    const FIXTURE_BIG_CHUNKS: usize = 2;
    const FIXTURE_BIG_CHUNK_KEYS: usize = 3;

    /// Expected `json_to_dynamic` node visits for one full conversion pass:
    /// every node including each container root counts once. Computed from the
    /// same constants `conversion_fixture` builds its exchange from.
    fn fixture_nodes() -> usize {
        // Body: root object + one scalar leaf per key.
        let body = 1 + FIXTURE_BODY_KEYS;
        // Headers: scalar leaves only (the header map itself is not a JSON
        // node — each entry value is converted separately).
        let headers = FIXTURE_HEADER_KEYS;
        // `small`: root object + scalar leaves.
        let small = 1 + FIXTURE_SMALL_PROP_KEYS;
        // `big`: root object + one root object and scalar leaves per chunk.
        let big = 1 + FIXTURE_BIG_CHUNKS * (1 + FIXTURE_BIG_CHUNK_KEYS);
        body + headers + small + big
    }

    /// The bounded conversion fixture: a small `Body::Json` object, scalar
    /// headers, and two property object trees. Every value is a scalar leaf so
    /// the node count is a simple expression of the constants above.
    fn conversion_fixture() -> Exchange {
        let mut body = serde_json::Map::new();
        for index in 0..FIXTURE_BODY_KEYS {
            body.insert(format!("b{index}"), Value::from(index as u64));
        }
        let mut msg = Message::new(camel_language_api::Body::Json(Value::Object(body)));
        for index in 0..FIXTURE_HEADER_KEYS {
            msg.set_header(format!("h{index}"), Value::from(index as u64));
        }
        let mut exchange = Exchange::new(msg);

        let mut small = serde_json::Map::new();
        for index in 0..FIXTURE_SMALL_PROP_KEYS {
            small.insert(format!("k{index}"), Value::from(index as u64));
        }
        exchange.set_property("small", Value::Object(small));

        let mut big = serde_json::Map::new();
        for chunk_index in 0..FIXTURE_BIG_CHUNKS {
            let mut chunk = serde_json::Map::new();
            for key_index in 0..FIXTURE_BIG_CHUNK_KEYS {
                chunk.insert(
                    format!("k{key_index}"),
                    Value::from((chunk_index * FIXTURE_BIG_CHUNK_KEYS + key_index) as u64),
                );
            }
            big.insert(format!("c{chunk_index}"), Value::Object(chunk));
        }
        exchange.set_property("big", Value::Object(big));
        exchange
    }

    /// Compile a mutating script like the mutating path and compute its plan
    /// from the same exec AST.
    fn compile_planned(script: &str, limits: &RhaiLimitsConfig) -> (rhai::AST, BindingPlan) {
        let engine = RhaiLanguage::create_base_engine(limits);
        let ast = engine
            .compile(script)
            .expect("binding-plan test script compiles");
        let plan = BindingPlan::compute(&ast);
        (ast, plan)
    }

    /// The old `(value, body, headers, properties)` shape the counter/oracle
    /// tests destructure.
    type CommittedFields = (
        Value,
        Option<camel_language_api::Body>,
        std::collections::HashMap<String, Value>,
        std::collections::HashMap<String, Value>,
    );

    /// Apply the validated deltas onto the originals, restoring the old
    /// `(value, body, headers, properties)` shape the counter/oracle tests
    /// expect.
    fn commit_deltas(
        result: super::EvalMutResult,
        headers_orig: &std::collections::HashMap<String, Value>,
        properties_orig: &std::collections::HashMap<String, Value>,
    ) -> Result<CommittedFields, LanguageError> {
        let (value, header_deltas, property_deltas, body_change) = result?;
        let mut out_headers = headers_orig.clone();
        let mut out_properties = properties_orig.clone();
        super::apply_entry_deltas(&mut out_headers, header_deltas);
        super::apply_entry_deltas(&mut out_properties, property_deltas);
        Ok((value, body_change, out_headers, out_properties))
    }

    /// Sync-eval owned field clones of `exchange` under an explicit plan.
    ///
    /// Counter tests must call this (not the async `evaluate`) because the
    /// convert/diff counters are thread-local.
    fn eval_planned(
        ast: &rhai::AST,
        plan: &BindingPlan,
        limits: &RhaiLimitsConfig,
        exchange: &Exchange,
    ) -> Result<CommittedFields, LanguageError> {
        let headers = std::sync::Arc::new(exchange.input.headers.clone());
        let properties = std::sync::Arc::new(exchange.properties.clone());
        commit_deltas(
            RhaiLanguage::eval_mut_sync(
                ast,
                plan,
                limits,
                &exchange.input.body,
                &headers,
                &properties,
                &super::TestGate::disabled(),
            ),
            &headers,
            &properties,
        )
    }

    /// Sync-eval under the conservative `all_full()` plan (the forced leg of
    /// the computed-vs-forced oracle).
    fn eval_forced_full(
        ast: &rhai::AST,
        limits: &RhaiLimitsConfig,
        exchange: &Exchange,
    ) -> Result<CommittedFields, LanguageError> {
        commit_deltas(
            RhaiLanguage::eval_mut_sync_with_plan(
                ast,
                Some(&BindingPlan::all_full()),
                limits,
                exchange.input.body.clone(),
                exchange.input.headers.clone(),
                exchange.properties.clone(),
            ),
            &exchange.input.headers,
            &exchange.properties,
        )
    }

    /// One read-path evaluation converts each bound value exactly once. The
    /// forced all-`Full` mutating leg keeps that full-pass pin; the
    /// computed-plan leg converts only the pruned key the script reads.
    #[test]
    fn each_eval_converts_each_bound_value_exactly_once() {
        let limits = RhaiLimitsConfig::default();
        let engine = RhaiLanguage::create_base_engine(&limits);
        let read_ast = engine
            .compile("1 + 1")
            .expect("read-only expression compiles");
        let (mut_ast, _) = compile_planned("properties.small.k1 = 42;", &limits);
        let (planned_ast, planned_plan) =
            compile_planned("let v = properties.small.k1; v", &limits);
        let expected = fixture_nodes();
        let exchange = conversion_fixture();

        // READ path: `snapshot` converts, `eval_sync` receives converted values.
        let before = crate::converter::convert_node_visits();
        let snapshot = RhaiLanguage::snapshot(&exchange).expect("snapshot converts");
        RhaiLanguage::eval_sync(
            &read_ast,
            &limits,
            snapshot.body,
            snapshot.headers,
            snapshot.properties,
        )
        .expect("read evaluation succeeds");
        let read_delta = crate::converter::convert_node_visits() - before;

        // MUTATING path, forced all-`Full`: the pre-eval snapshots convert
        // inline, exactly one full pass.
        let before = crate::converter::convert_node_visits();
        let copies_before = snapshot_working_copies();
        eval_forced_full(&mut_ast, &limits, &exchange).expect("mutating evaluation succeeds");
        let mut_delta = crate::converter::convert_node_visits() - before;
        let full_copies = snapshot_working_copies() - copies_before;

        // MUTATING path, computed plan: only the read key's value converts and
        // only `properties` is bound.
        let before = crate::converter::convert_node_visits();
        let copies_before = snapshot_working_copies();
        eval_planned(&planned_ast, &planned_plan, &limits, &exchange)
            .expect("planned evaluation succeeds");
        let planned_delta = crate::converter::convert_node_visits() - before;
        let planned_copies = snapshot_working_copies() - copies_before;

        assert_eq!(
            read_delta, expected,
            "one read evaluation must convert each JSON node exactly once"
        );
        assert_eq!(
            mut_delta, expected,
            "the forced all-Full mutating leg must convert each JSON node exactly once"
        );
        assert_eq!(
            planned_delta,
            1 + FIXTURE_SMALL_PROP_KEYS,
            "the computed plan converts exactly the read key's value"
        );
        assert_eq!(
            full_copies, 2,
            "the all-Full leg takes one working copy per container (headers + properties)"
        );
        assert_eq!(
            planned_copies, 1,
            "skipped containers add no working copy; only properties is bound"
        );
    }

    /// Repeated evaluations of the same unchanged exchange neither accumulate
    /// conversion work nor deep container copies. The read path and the forced
    /// all-`Full` mutating leg pin one full pass per evaluation; the
    /// computed-plan leg pins the pruned conversion and one working copy, with
    /// skipped containers adding none.
    #[test]
    fn repeated_evaluations_do_not_accumulate_copies() {
        const EVALUATIONS: usize = 5;
        let limits = RhaiLimitsConfig::default();
        let engine = RhaiLanguage::create_base_engine(&limits);
        let read_ast = engine
            .compile("1 + 1")
            .expect("read-only expression compiles");
        let (mut_ast, _) = compile_planned("properties.small.k1 = 42;", &limits);
        let (planned_ast, planned_plan) =
            compile_planned("let v = properties.small.k1; v", &limits);
        let exchange = conversion_fixture();

        // READ path: 5 × snapshot + eval_sync.
        let nodes_before = crate::converter::convert_node_visits();
        let copies_before = snapshot_working_copies();
        for _ in 0..EVALUATIONS {
            let snapshot = RhaiLanguage::snapshot(&exchange).expect("snapshot converts");
            RhaiLanguage::eval_sync(
                &read_ast,
                &limits,
                snapshot.body,
                snapshot.headers,
                snapshot.properties,
            )
            .expect("read evaluation succeeds");
        }
        let read_nodes = crate::converter::convert_node_visits() - nodes_before;
        let read_copies = snapshot_working_copies() - copies_before;

        // MUTATING path, forced all-`Full`: 5 × eval.
        let nodes_before = crate::converter::convert_node_visits();
        let copies_before = snapshot_working_copies();
        for _ in 0..EVALUATIONS {
            eval_forced_full(&mut_ast, &limits, &exchange).expect("mutating evaluation succeeds");
        }
        let mut_nodes = crate::converter::convert_node_visits() - nodes_before;
        let mut_copies = snapshot_working_copies() - copies_before;

        // MUTATING path, computed plan: 5 × eval.
        let nodes_before = crate::converter::convert_node_visits();
        let copies_before = snapshot_working_copies();
        for _ in 0..EVALUATIONS {
            let plan = &planned_plan;
            eval_planned(&planned_ast, plan, &limits, &exchange)
                .expect("planned evaluation succeeds");
        }
        let planned_nodes = crate::converter::convert_node_visits() - nodes_before;
        let planned_copies = snapshot_working_copies() - copies_before;

        let expected_nodes = fixture_nodes() * EVALUATIONS;
        assert_eq!(
            read_nodes, expected_nodes,
            "read-path node visits must stay exactly one conversion pass per evaluation"
        );
        assert_eq!(
            mut_nodes, expected_nodes,
            "the all-Full mutating leg must stay exactly one conversion pass per evaluation"
        );
        assert_eq!(
            planned_nodes,
            (1 + FIXTURE_SMALL_PROP_KEYS) * EVALUATIONS,
            "the computed plan must convert only the pruned key, once per evaluation"
        );
        assert_eq!(
            read_copies,
            2 * EVALUATIONS,
            "the read path takes one working copy per container (headers + properties) per evaluation"
        );
        assert_eq!(
            mut_copies,
            2 * EVALUATIONS,
            "the all-Full mutating leg takes one working copy per container per evaluation"
        );
        assert_eq!(
            planned_copies, EVALUATIONS,
            "the computed plan binds only properties; skipped containers add no working copy"
        );
        assert_eq!(
            read_copies + mut_copies,
            4 * EVALUATIONS,
            "the read path and the all-Full mutating leg together take exactly 20 copies"
        );
    }

    // ── mission 664 probe (bd rc-m01r9): conversions per evaluation at scale ──

    /// Exact per-evaluation node-visit counts at two map sizes, W and D shapes.
    ///
    /// Documents today's eager contract (bd rc-m01r9 probe evidence): ONE
    /// mutating evaluation converts EVERY property node even though the probe
    /// script touches a single entry. W: N scalar top-level properties map to
    /// exactly N node visits. D: one `buffer` property holding an N-entry map
    /// maps to exactly N + 1 (the buffer root counts once). The script reads
    /// and writes exactly one entry in both shapes. If a lazy-binding fix
    /// ever lands, these assertions must be REWRITTEN to the lazy contract —
    /// they pin the O(total-buffer)-per-evaluation cost the mission reported.
    #[test]
    fn probe_conversions_per_evaluation_scale_with_total_buffer() {
        const N_SMALL: usize = 100;
        const N_LARGE: usize = 1000;

        fn text_exchange() -> Exchange {
            Exchange::new(Message::new(camel_language_api::Body::Text(String::new())))
        }

        fn wide_exchange(n: usize) -> Exchange {
            let mut ex = text_exchange();
            for i in 0..n {
                ex.set_property(format!("k{i}"), Value::from(i as i64));
            }
            ex
        }

        fn deep_exchange(n: usize) -> Exchange {
            let mut ex = text_exchange();
            let mut buffer = serde_json::Map::new();
            for i in 0..n {
                buffer.insert(format!("k{i}"), Value::from(i as i64));
            }
            ex.set_property("buffer", Value::Object(buffer));
            ex
        }

        let limits = RhaiLimitsConfig::default();
        let engine = RhaiLanguage::create_base_engine(&limits);
        let wide_ast = engine
            .compile(r#"let x = properties["k0"]; properties["k0"] = x + 1; x"#)
            .expect("wide probe script compiles");
        let deep_ast = engine
            .compile(r#"let x = properties["buffer"]["k0"]; properties["buffer"]["k0"] = x + 1; x"#)
            .expect("deep probe script compiles");
        let wide_plan = BindingPlan::compute(&wide_ast);
        let deep_plan = BindingPlan::compute(&deep_ast);

        let eval_once = |ast: &rhai::AST, plan: &BindingPlan, ex: &Exchange| {
            let before = crate::converter::convert_node_visits();
            let headers = std::sync::Arc::new(ex.input.headers.clone());
            let properties = std::sync::Arc::new(ex.properties.clone());
            commit_deltas(
                RhaiLanguage::eval_mut_sync(
                    ast,
                    plan,
                    &limits,
                    &ex.input.body,
                    &headers,
                    &properties,
                    &super::TestGate::disabled(),
                ),
                &headers,
                &properties,
            )
            .expect("probe evaluation succeeds");
            crate::converter::convert_node_visits() - before
        };

        let w_small = eval_once(&wide_ast, &wide_plan, &wide_exchange(N_SMALL));
        let w_large = eval_once(&wide_ast, &wide_plan, &wide_exchange(N_LARGE));
        let d_small = eval_once(&deep_ast, &deep_plan, &deep_exchange(N_SMALL));
        let d_large = eval_once(&deep_ast, &deep_plan, &deep_exchange(N_LARGE));

        println!("PROBE W N={N_SMALL} node_visits_per_eval={w_small}");
        println!("PROBE W N={N_LARGE} node_visits_per_eval={w_large}");
        println!("PROBE D N={N_SMALL} node_visits_per_eval={d_small}");
        println!("PROBE D N={N_LARGE} node_visits_per_eval={d_large}");

        // W: every scalar property converts on every evaluation, touched or not.
        assert_eq!(w_small, N_SMALL, "W: one node visit per property per eval");
        assert_eq!(w_large, N_LARGE, "W: visits scale with property count");
        // D: the buffer root plus every leaf, touched or not.
        assert_eq!(d_small, N_SMALL + 1, "D: buffer root + one visit per leaf");
        assert_eq!(d_large, N_LARGE + 1, "D: buffer root + one visit per leaf");
    }

    // ── rhai-lean-transaction-spike pins: counters phase 2 rewrites ──

    /// Text-body exchange carrying one `buf` property: a flat object of `n`
    /// zero-padded scalar keys `k000..k{n-1}`. Zero padding makes the
    /// lexicographic map order equal the numeric order, so `k999` is the
    /// LAST key and the differ walk has no early exit.
    fn flat_buf_exchange(n: usize) -> Exchange {
        let mut exchange =
            Exchange::new(Message::new(camel_language_api::Body::Text(String::new())));
        let mut buf = serde_json::Map::new();
        for i in 0..n {
            buf.insert(format!("k{i:03}"), Value::from(i as i64));
        }
        exchange.set_property("buf", Value::Object(buf));
        exchange
    }

    /// The PROPERTIES-LEVEL diff pair the transaction itself works with: one
    /// `buf` key holding the whole nested N-entry object, built through the
    /// single inbound converter, then deep-cloned with the nested `k999`
    /// entry mutated.
    fn flat_buf_diff_pair(exchange: &Exchange) -> (rhai::Map, rhai::Map) {
        let mut pre_map = rhai::Map::new();
        for (k, v) in &exchange.properties {
            pre_map.insert(
                k.clone().into(),
                crate::converter::json_to_dynamic(v, "property entry")
                    .expect("property entry converts"),
            );
        }
        let mut post_map = pre_map.clone();
        let mut buf = post_map
            .get("buf")
            .expect("buf entry present")
            .clone()
            .cast::<rhai::Map>();
        buf.insert("k999".into(), rhai::Dynamic::from(42_i64));
        post_map.insert("buf".into(), rhai::Dynamic::from(buf));
        (pre_map, post_map)
    }

    /// The phase-2 TARGET is "zero EXTRA full-map write-back conversions
    /// beyond the touched entry" (consultation target: outbound 1). This name
    /// states that target; the assertions pin TODAY's eager reality so phase 2
    /// rewrites them deliberately.
    ///
    /// Two measurement levels are pinned separately and must never be
    /// conflated:
    /// - PROPERTIES-LEVEL `map_deltas` on a map holding the `buf` key with the
    ///   nested N-entry object. The changed `buf` entry is converted as ONE
    ///   whole container, so the outbound delta is `N + 1`: 1 visit for the
    ///   `buf` container + N child visits. Buf-level numbers would differ
    ///   (N changed entries / 1 outbound) and are NOT a design discrepancy.
    /// - A full `eval_mut_sync` adds exactly one more outbound visit for the
    ///   scalar eval result, hence `N + 2`.
    ///
    /// Inbound stays `N + 1` around the same evaluation: the pre-eval
    /// snapshot converts the `buf` container and its N children. That pinned
    /// contract is what hides the outbound work phase 2 removes.
    #[test]
    fn outbound_counter_is_zero_today() {
        const N: usize = 1000;
        let limits = RhaiLimitsConfig::default();
        let engine = RhaiLanguage::create_base_engine(&limits);
        let ast = engine
            .compile("properties.buf.k999 = 42;")
            .expect("mutating script compiles");
        let plan = BindingPlan::compute(&ast);
        let exchange = flat_buf_exchange(N);
        let (pre_map, post_map) = flat_buf_diff_pair(&exchange);

        // PROPERTIES-LEVEL write-back: the `buf` container converts as one
        // changed entry, so 1 container visit + N child visits.
        let before = crate::converter::outbound_node_visits();
        crate::transaction::map_deltas(&pre_map, &post_map, "property entry")
            .expect("map deltas convert");
        let map_deltas_outbound = crate::converter::outbound_node_visits() - before;

        // One mutating evaluation under the computed plan (properties Full,
        // body and headers skipped): write-back again (N + 1) plus the scalar
        // eval result (+1).
        let before_inbound = crate::converter::convert_node_visits();
        let before_outbound = crate::converter::outbound_node_visits();
        eval_planned(&ast, &plan, &limits, &exchange).expect("mutating evaluation succeeds");
        let eval_inbound = crate::converter::convert_node_visits() - before_inbound;
        let eval_outbound = crate::converter::outbound_node_visits() - before_outbound;

        assert_eq!(
            map_deltas_outbound,
            N + 1,
            "properties-level write-back: 1 buf container + N child outbound visits"
        );
        assert_eq!(
            eval_outbound,
            N + 2,
            "one mutating eval: write-back (N + 1) + scalar eval result (+1)"
        );
        assert_eq!(
            eval_inbound,
            N + 1,
            "inbound pre-eval snapshot: 1 buf container + N child visits"
        );
    }

    /// Same fixture and script as [`outbound_counter_is_zero_today`], but for
    /// the differ-walk counter. The walk visits the `buf` container and all N
    /// children because `k999` is lexicographically last, so no early exit:
    /// the properties-level `map_deltas` delta is `N + 1`.
    ///
    /// The computed plan leaves the body unbound, so its evaluation walks only
    /// the properties (`N + 1`). The forced all-`Full` leg adds one more
    /// comparison for the unchanged text body, hence `N + 2`.
    #[test]
    fn diff_counter_counts_the_full_walk_today() {
        const N: usize = 1000;
        let limits = RhaiLimitsConfig::default();
        let engine = RhaiLanguage::create_base_engine(&limits);
        let ast = engine
            .compile("properties.buf.k999 = 42;")
            .expect("mutating script compiles");
        let plan = BindingPlan::compute(&ast);
        let exchange = flat_buf_exchange(N);
        let (pre_map, post_map) = flat_buf_diff_pair(&exchange);

        // PROPERTIES-LEVEL: 1 `buf` container comparison + N child
        // comparisons (no early exit before the last key).
        let before = crate::transaction::diff_node_visits();
        crate::transaction::map_deltas(&pre_map, &post_map, "property entry")
            .expect("map deltas convert");
        let map_deltas_diff = crate::transaction::diff_node_visits() - before;

        // Computed plan: body and headers are unbound, so only the properties
        // walk (N + 1) runs.
        let before = crate::transaction::diff_node_visits();
        eval_planned(&ast, &plan, &limits, &exchange).expect("mutating evaluation succeeds");
        let computed_diff = crate::transaction::diff_node_visits() - before;

        // Forced all-Full: the same properties walk plus one comparison of the
        // unchanged text body.
        let before = crate::transaction::diff_node_visits();
        eval_forced_full(&ast, &limits, &exchange).expect("all-Full evaluation succeeds");
        let forced_diff = crate::transaction::diff_node_visits() - before;

        assert_eq!(
            map_deltas_diff,
            N + 1,
            "properties-level diff: 1 buf container + N child comparisons"
        );
        assert_eq!(
            computed_diff,
            N + 1,
            "the computed plan walks only the properties (body unbound): N + 1"
        );
        assert_eq!(
            forced_diff,
            N + 2,
            "the all-Full leg adds the unchanged body comparison: N + 2"
        );
    }

    // ── rhai-binding-plan task 1.2: plan application + JSON-backed readers ──

    /// Assert a failed evaluation is the contracted map-size limit error.
    fn assert_map_size_limit(err: &LanguageError) {
        match err {
            LanguageError::EvalFailure {
                class: ExpressionErrorClass::Limit,
                detail: Some(detail),
                ..
            } => assert_eq!(detail, "max-map-size 4 exceeded"),
            other => panic!("expected max-map-size limit failure, got: {other:?}"),
        }
    }

    #[test]
    fn unreferenced_property_is_not_converted() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned(r#"headers["h"] = 1; 7"#, &limits);
        assert_eq!(plan.properties, ContainerPlan::Skip);

        fn exchange_with_big(big: bool) -> Exchange {
            let mut exchange = Exchange::new(Message::default());
            if big {
                let mut inner = serde_json::Map::new();
                for i in 0..5000_u64 {
                    inner.insert(format!("k{i}"), Value::from(i));
                }
                exchange
                    .properties
                    .insert("big".to_string(), Value::Object(inner));
            }
            exchange
                .properties
                .insert("other".to_string(), Value::from(1));
            exchange
        }

        let big = exchange_with_big(true);
        let small = exchange_with_big(false);

        let before = crate::converter::convert_node_visits();
        let big_out = eval_planned(&ast, &plan, &limits, &big).expect("big fixture evaluates");
        let big_delta = crate::converter::convert_node_visits() - before;

        // The `None` override recomputes the same plan from the AST and
        // produces the identical transaction.
        let recomputed = commit_deltas(
            RhaiLanguage::eval_mut_sync_with_plan(
                &ast,
                None,
                &limits,
                big.input.body.clone(),
                big.input.headers.clone(),
                big.properties.clone(),
            ),
            &big.input.headers,
            &big.properties,
        )
        .expect("computed-plan override evaluates");
        assert_eq!(
            recomputed, big_out,
            "the None override must equal the cached plan"
        );

        let before = crate::converter::convert_node_visits();
        let small_out =
            eval_planned(&ast, &plan, &limits, &small).expect("small fixture evaluates");
        let small_delta = crate::converter::convert_node_visits() - before;

        assert_eq!(
            big_delta, 0,
            "skipped properties, skipped body, and empty headers convert nothing"
        );
        assert_eq!(
            big_delta, small_delta,
            "the big fixture's inbound cost must match the fixture without it"
        );
        assert_eq!(
            big_out.3, big.properties,
            "the returned properties map must stay bit-identical"
        );
        assert_eq!(small_out.3, small.properties);

        // Control: forcing the same container to `Full` converts its whole
        // buffer.
        let mut forced = plan.clone();
        forced.properties = ContainerPlan::Full;
        forced.may_mutate.properties = true;
        let before = crate::converter::convert_node_visits();
        let forced_out = eval_planned(&ast, &forced, &limits, &big).expect("forced evaluation");
        let forced_delta = crate::converter::convert_node_visits() - before;
        assert!(
            forced_delta > 0,
            "the forced Full control must convert the buffer"
        );
        assert_eq!(forced_out.3, big.properties);
    }

    #[test]
    fn pruned_property_map_converts_only_the_literal_keys() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned(
            r#"let s = [properties.a.x, properties["b"]["y"]]; s"#,
            &limits,
        );

        fn fixture() -> Exchange {
            let mut exchange = Exchange::new(Message::default());
            for (key, base) in [("a", 1_i64), ("b", 3_i64)] {
                let mut object = serde_json::Map::new();
                object.insert("x".to_string(), Value::from(base));
                object.insert("y".to_string(), Value::from(base + 1));
                exchange
                    .properties
                    .insert(key.to_string(), Value::Object(object));
            }
            for i in 0..100_i64 {
                exchange
                    .properties
                    .insert(format!("filler_{i}"), Value::from(i));
            }
            exchange
        }

        let exchange = fixture();
        let before = crate::converter::convert_node_visits();
        let computed = eval_planned(&ast, &plan, &limits, &exchange).expect("pruned evaluation");
        let computed_delta = crate::converter::convert_node_visits() - before;

        assert_eq!(
            computed_delta, 6,
            "two `{{x, y}}` objects: map node + two scalars each"
        );
        assert_eq!(
            computed.0,
            Value::Array(vec![Value::from(1), Value::from(4)]),
            "the pruned keys read their stored values"
        );
        assert_eq!(
            computed.3, exchange.properties,
            "a read-only pruned map commits nothing"
        );

        let mut forced = plan.clone();
        forced.properties = ContainerPlan::Full;
        forced.may_mutate.properties = true;
        let before = crate::converter::convert_node_visits();
        eval_planned(&ast, &forced, &limits, &exchange).expect("forced evaluation");
        let forced_delta = crate::converter::convert_node_visits() - before;
        assert_eq!(
            forced_delta, 106,
            "Full converts the 100 filler scalars too"
        );
    }

    #[test]
    fn skipped_container_write_back_does_not_run() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned(r#"headers["h"] = 1; 7"#, &limits);

        let mut exchange = Exchange::new(Message::default());
        exchange
            .properties
            .insert("keep".to_string(), Value::String("v".to_string()));

        let before = crate::transaction::diff_node_visits();
        let computed = eval_planned(&ast, &plan, &limits, &exchange).expect("skipped evaluation");
        let computed_delta = crate::transaction::diff_node_visits() - before;

        assert_eq!(
            computed_delta, 0,
            "a skipped container runs no write-back diff"
        );
        assert_eq!(computed.3, exchange.properties);

        let mut forced = plan.clone();
        forced.properties = ContainerPlan::Full;
        forced.may_mutate.properties = true;
        let before = crate::transaction::diff_node_visits();
        let forced_out =
            eval_planned(&ast, &forced, &limits, &exchange).expect("forced evaluation");
        let forced_delta = crate::transaction::diff_node_visits() - before;
        assert!(
            forced_delta > 0,
            "the forced Full control walks the properties map"
        );
        assert_eq!(forced_out.3, exchange.properties);
    }

    // ── rhai-binding-plan task 2.1: may_mutate skips the compare ──

    #[test]
    fn mutated_rebinding_keeps_compare() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned("let properties = #{replaced: 12}; 7", &limits);
        assert!(
            plan.may_mutate.properties,
            "a binder may mutate the scope binding even with a pruned plan"
        );

        let mut exchange = Exchange::new(Message::default());
        exchange.properties.insert("a".to_string(), Value::from(1));

        let out = eval_planned(&ast, &plan, &limits, &exchange).expect("rebinding eval");

        let mut expected = std::collections::HashMap::new();
        expected.insert("replaced".to_string(), Value::from(12));
        assert_eq!(
            out.3, expected,
            "the replacement map is committed exactly (the round-3 hole)"
        );
    }

    #[test]
    fn unmutated_literal_read_skips_compare() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned("let v = properties.a; v", &limits);
        assert!(
            matches!(plan.properties, ContainerPlan::Pruned(_)),
            "a literal read binds only its key"
        );
        assert!(
            !plan.may_mutate.properties,
            "a literal read cannot mutate the container"
        );

        let mut exchange = Exchange::new(Message::default());
        exchange.properties.insert("a".to_string(), Value::from(1));

        let before = crate::transaction::diff_node_visits();
        let computed = eval_planned(&ast, &plan, &limits, &exchange).expect("computed leg");
        let computed_delta = crate::transaction::diff_node_visits() - before;

        // Same pruned plan, only the flag forced back to the conservative
        // value: the single pruned-key comparison must run.
        let mut forced = plan.clone();
        forced.may_mutate = ContainerFlags::ALL_TRUE;
        let before = crate::transaction::diff_node_visits();
        let all_true = eval_planned(&ast, &forced, &limits, &exchange).expect("all-true leg");
        let all_true_delta = crate::transaction::diff_node_visits() - before;

        assert_eq!(
            computed_delta, 0,
            "may_mutate == false must skip the pruned-key comparison"
        );
        assert_eq!(
            all_true_delta, 1,
            "forcing ALL_TRUE runs the single pruned-key comparison"
        );
        assert_eq!(
            computed.3, all_true.3,
            "the returned properties are identical either way"
        );
        assert_eq!(computed.3, exchange.properties);
    }

    #[test]
    fn call_argument_mutation_commits_through_the_shared_handle() {
        let limits = RhaiLimitsConfig::default();

        // A script function receives its argument by value (rhai's copy-on-call
        // semantics): the callee's local write does not reach the caller. The
        // call-argument clause still keeps the compare on, and this pin fails
        // if the plan ever claims the container is unmutated (delta 0) or if
        // rhai starts sharing on plain call arguments.
        let (ast, plan) =
            compile_planned("fn f(m) { m.x = 1; } f(properties); properties.x", &limits);
        assert!(
            plan.may_mutate.properties,
            "a container passed to a call may mutate it"
        );
        let mut exchange = Exchange::new(Message::default());
        exchange.properties.insert("x".to_string(), Value::from(0));
        let before = crate::transaction::diff_node_visits();
        let out = eval_planned(&ast, &plan, &limits, &exchange).expect("call-arg eval");
        let compared = crate::transaction::diff_node_visits() - before;
        let mut original = std::collections::HashMap::new();
        original.insert("x".to_string(), Value::from(0));
        assert_eq!(
            out.3, original,
            "rhai passes script-fn arguments by value, so nothing commits"
        );
        assert_eq!(
            compared, 1,
            "the consumer must still run the compare for the call argument"
        );

        // The same binding clause over a native `&mut` receiver: the argument
        // is the scope variable itself, so the in-place write commits.
        let (ast, plan) = compile_planned(
            "call(Fn(\"set\"), properties, \"x\", 1); properties.x",
            &limits,
        );
        assert!(
            plan.may_mutate.properties,
            "a container passed to a call may mutate it"
        );
        let mut exchange = Exchange::new(Message::default());
        exchange.properties.insert("x".to_string(), Value::from(0));
        let out = eval_planned(&ast, &plan, &limits, &exchange).expect("native call-arg eval");
        let mut expected = std::collections::HashMap::new();
        expected.insert("x".to_string(), Value::from(1));
        assert_eq!(
            out.3, expected,
            "the in-place mutation through the shared call-arg handle commits"
        );
    }

    #[tokio::test]
    async fn same_observable_result_planned_or_forced_full() {
        let limits = RhaiLimitsConfig::default();

        fn fixture() -> Exchange {
            let mut exchange = Exchange::new(Message::default());
            exchange.properties.insert("a".to_string(), Value::from(1));
            exchange
                .properties
                .insert("kept".to_string(), Value::String("old".to_string()));
            exchange.properties.insert("b".to_string(), Value::from(1));
            exchange
        }

        let rows = [
            r#"let v = properties.a; headers["h"] = 1; v"#,
            r#"properties.b += 1; 7"#,
        ];
        for script in rows {
            let (ast, plan) = compile_planned(script, &limits);
            let exchange = fixture();
            let computed = eval_planned(&ast, &plan, &limits, &exchange).expect("computed leg");
            let forced = eval_forced_full(&ast, &limits, &exchange).expect("forced leg");
            assert_eq!(computed.0, forced.0, "result differs for: {script}");
            assert_eq!(computed.1, forced.1, "body differs for: {script}");
            assert_eq!(computed.2, forced.2, "headers differ for: {script}");
            assert_eq!(computed.3, forced.3, "properties differ for: {script}");
            if script.contains("+=") {
                assert_eq!(
                    computed.3.get("kept"),
                    Some(&Value::String("old".to_string())),
                    "retained key must keep its stored value"
                );
                assert_eq!(computed.3.get("b"), Some(&Value::from(2)));
            }
        }

        // The computed plan exercised through the public async wrapper and
        // materialized onto an input clone.
        let script = r#"let v = properties.a; headers["h"] = 1; v"#;
        let (ast, plan) = compile_planned(script, &limits);
        let exchange = fixture();
        let computed = eval_planned(&ast, &plan, &limits, &exchange).expect("computed leg");
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(script)
            .expect("mutating script compiles");
        let mut wrapper_exchange = fixture();
        let value = expr
            .evaluate(&mut wrapper_exchange)
            .await
            .expect("wrapper evaluation succeeds");
        assert_eq!(value, computed.0);
        assert_eq!(wrapper_exchange.input.headers, computed.2);
        assert_eq!(wrapper_exchange.properties, computed.3);
        assert!(computed.1.is_none(), "the body was never referenced");
        assert!(matches!(wrapper_exchange.input.body, Body::Empty));
    }

    #[test]
    fn computed_and_forced_full_agree_per_surface() {
        let limits = RhaiLimitsConfig::default();

        fn fixture() -> Exchange {
            let mut exchange = Exchange::new(Message::default());
            exchange.properties.insert("a".to_string(), Value::from(1));
            exchange
                .properties
                .insert("kept".to_string(), Value::String("old".to_string()));
            exchange.properties.insert("b".to_string(), Value::from(1));
            exchange
                .properties
                .insert("k".to_string(), Value::String("stored".to_string()));
            exchange
        }

        fn properties_with_b(b: i64) -> std::collections::HashMap<String, Value> {
            let mut map = std::collections::HashMap::new();
            map.insert("a".to_string(), Value::from(1));
            map.insert("kept".to_string(), Value::String("old".to_string()));
            map.insert("b".to_string(), Value::from(b));
            map.insert("k".to_string(), Value::String("stored".to_string()));
            map
        }

        struct SurfaceRow {
            script: &'static str,
            expected_result: Option<Value>,
            expected_properties: std::collections::HashMap<String, Value>,
            reader_only: bool,
        }

        let mut replaced = std::collections::HashMap::new();
        replaced.insert("r".to_string(), Value::from(1));

        let rows = vec![
            SurfaceRow {
                script: "properties.b = 2;",
                expected_result: None,
                expected_properties: properties_with_b(2),
                reader_only: false,
            },
            SurfaceRow {
                script: r#"properties["b"] = 2;"#,
                expected_result: None,
                expected_properties: properties_with_b(2),
                reader_only: false,
            },
            SurfaceRow {
                script: "properties.b += 1;",
                expected_result: None,
                expected_properties: properties_with_b(2),
                reader_only: false,
            },
            SurfaceRow {
                script: "let n = properties.keys().len(); n",
                expected_result: Some(Value::from(4)),
                expected_properties: properties_with_b(1),
                reader_only: false,
            },
            SurfaceRow {
                script: "let s = to_string(properties.a); s",
                expected_result: Some(Value::String("1".to_string())),
                expected_properties: properties_with_b(1),
                reader_only: false,
            },
            SurfaceRow {
                script: r#"let d = is_def_var("properties"); d"#,
                expected_result: Some(Value::Bool(true)),
                expected_properties: properties_with_b(1),
                reader_only: false,
            },
            SurfaceRow {
                script: "let properties = #{r: 1}; 7",
                expected_result: Some(Value::from(7)),
                expected_properties: replaced,
                reader_only: false,
            },
            SurfaceRow {
                script: r#"call(Fn("property"), "k")"#,
                expected_result: Some(Value::String("stored".to_string())),
                expected_properties: properties_with_b(1),
                reader_only: true,
            },
            SurfaceRow {
                script: r#"Fn("property").call("k")"#,
                expected_result: Some(Value::String("stored".to_string())),
                expected_properties: properties_with_b(1),
                reader_only: true,
            },
            SurfaceRow {
                script: r#"let f = Fn("property"); call(f, "k")"#,
                expected_result: Some(Value::String("stored".to_string())),
                expected_properties: properties_with_b(1),
                reader_only: true,
            },
            SurfaceRow {
                script: r#"let n = "property"; ["k"].map(Fn(n))"#,
                expected_result: Some(Value::Array(vec![Value::String("stored".to_string())])),
                expected_properties: properties_with_b(1),
                reader_only: true,
            },
            SurfaceRow {
                script: r#"["k"].map(Fn("property"))"#,
                expected_result: Some(Value::Array(vec![Value::String("stored".to_string())])),
                expected_properties: properties_with_b(1),
                reader_only: true,
            },
        ];

        for row in rows {
            let (ast, plan) = compile_planned(row.script, &limits);
            if row.reader_only {
                assert_eq!(plan.properties, ContainerPlan::Skip, "{}", row.script);
                assert_eq!(plan.headers, ContainerPlan::Skip, "{}", row.script);
                assert_eq!(plan.body, ContainerPlan::Skip, "{}", row.script);
            }
            let exchange = fixture();
            let computed =
                eval_planned(&ast, &plan, &limits, &exchange).expect("computed leg evaluates");
            let forced = eval_forced_full(&ast, &limits, &exchange).expect("forced leg evaluates");
            assert_eq!(computed.0, forced.0, "result differs for: {}", row.script);
            assert_eq!(computed.1, forced.1, "body differs for: {}", row.script);
            assert_eq!(computed.2, forced.2, "headers differ for: {}", row.script);
            assert_eq!(
                computed.3, forced.3,
                "properties differ for: {}",
                row.script
            );
            if let Some(expected) = &row.expected_result {
                assert_eq!(&computed.0, expected, "unexpected result: {}", row.script);
            }
            assert_eq!(
                computed.3, row.expected_properties,
                "unexpected outgoing properties: {}",
                row.script
            );
        }
    }

    #[test]
    fn two_key_read_matches_full_binding() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned(
            "let x = properties.p0; let y = properties.p5000; [x, y]",
            &limits,
        );
        assert!(matches!(plan.properties, ContainerPlan::Pruned(_)));

        let mut exchange = Exchange::new(Message::default());
        exchange.properties.insert("p0".to_string(), Value::from(1));
        exchange
            .properties
            .insert("p5000".to_string(), Value::from(4));
        for i in 1..5000_i64 {
            exchange.properties.insert(format!("p{i}"), Value::from(i));
        }

        let computed = eval_planned(&ast, &plan, &limits, &exchange).expect("computed leg");
        let forced = eval_forced_full(&ast, &limits, &exchange).expect("forced leg");

        assert_eq!(
            computed.0,
            Value::Array(vec![Value::from(1), Value::from(4)])
        );
        assert_eq!(computed.0, forced.0);
        assert_eq!(computed.1, forced.1);
        assert_eq!(computed.2, forced.2);
        assert_eq!(computed.3, forced.3);
        assert_eq!(computed.2, exchange.input.headers, "headers unchanged");
        assert_eq!(computed.3, exchange.properties, "properties unchanged");
        assert!(computed.1.is_none(), "body untouched");
    }

    #[tokio::test]
    async fn written_container_size_limit_matches_full_binding() {
        let limits = RhaiLimitsConfig {
            max_map_size: Some(4),
            ..Default::default()
        };
        let script = "properties.b = 2; 7";
        let (ast, plan) = compile_planned(script, &limits);
        assert_eq!(
            plan.properties,
            ContainerPlan::Full,
            "a write binds in full"
        );

        fn fixture() -> Exchange {
            let mut exchange = Exchange::new(Message::default());
            let mut nested = serde_json::Map::new();
            for i in 1..=4 {
                nested.insert(format!("n{i}"), Value::from(1));
            }
            exchange
                .properties
                .insert("nested".to_string(), Value::Object(nested));
            exchange
        }

        let exchange = fixture();
        let computed = eval_planned(&ast, &plan, &limits, &exchange).expect_err("computed fails");
        let forced = eval_forced_full(&ast, &limits, &exchange).expect_err("forced fails");
        assert_map_size_limit(&computed);
        assert_map_size_limit(&forced);
        assert_eq!(
            format!("{computed:?}"),
            format!("{forced:?}"),
            "computed and forced runs must fail identically"
        );

        // Rollback through the PUBLIC error path: the real exchange must be
        // bit-identical after the refused evaluation.
        let lang = RhaiLanguage::with_limits(limits);
        let expr = lang
            .create_mutating_expression(script)
            .expect("mutating script compiles");
        let mut public_exchange = fixture();
        let headers_before = public_exchange.input.headers.clone();
        let properties_before = public_exchange.properties.clone();
        let body_before = public_exchange.input.body.clone();
        let err = expr
            .evaluate(&mut public_exchange)
            .await
            .expect_err("public evaluation must fail");
        assert_map_size_limit(&err);
        assert_eq!(public_exchange.input.headers, headers_before);
        assert_eq!(public_exchange.properties, properties_before);
        assert_eq!(public_exchange.input.body, body_before);
    }

    #[tokio::test]
    async fn skipped_stream_body_stays_unbound() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(r#"headers["h"] = 1; 7"#)
            .expect("mutating script compiles");
        let (mut exchange, handle) = stream_exchange();
        let value = expr
            .evaluate(&mut exchange)
            .await
            .expect("a skipped body must not refuse");
        assert_eq!(value, Value::from(7));
        assert_eq!(
            exchange.input.headers.get("h"),
            Some(&Value::from(1)),
            "the headers write still lands"
        );
        assert_body_still_stream(&exchange, &handle);
    }

    #[tokio::test]
    async fn bound_stream_body_refusal_still_enforced() {
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression("let x = body.len(); 7")
            .expect("mutating script compiles");
        let (mut exchange, _handle) = stream_exchange();
        let err = expr
            .evaluate(&mut exchange)
            .await
            .expect_err("reading a bound stream body must refuse");
        assert_stream_body_conversion(&err);
    }

    #[test]
    fn has_only_skip_reads_json_containment() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned(
            r#"[has_property("absent"), has_property("nullkey"), has_header("absent"), has_header("nullkey")]"#,
            &limits,
        );
        assert_eq!(plan.properties, ContainerPlan::Skip);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);

        let mut exchange = Exchange::new(Message::default());
        exchange
            .properties
            .insert("nullkey".to_string(), Value::Null);
        exchange
            .input
            .headers
            .insert("nullkey".to_string(), Value::Null);

        let out = eval_planned(&ast, &plan, &limits, &exchange).expect("presence-only evaluation");
        assert_eq!(
            out.0,
            Value::Array(vec![
                Value::Bool(false),
                Value::Bool(true),
                Value::Bool(false),
                Value::Bool(true),
            ]),
            "presence readers answer from the pre-run JSON map while nothing is bound"
        );
        assert_eq!(out.3, exchange.properties);
        assert_eq!(out.2, exchange.input.headers);
    }

    #[test]
    fn pruned_container_mixed_presence_uses_json() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned(
            r#"let v = properties.a; [v, has_property("nullkey")]"#,
            &limits,
        );
        assert!(matches!(plan.properties, ContainerPlan::Pruned(_)));

        let mut exchange = Exchange::new(Message::default());
        exchange.properties.insert("a".to_string(), Value::from(1));
        exchange
            .properties
            .insert("nullkey".to_string(), Value::Null);

        let out = eval_planned(&ast, &plan, &limits, &exchange).expect("mixed presence evaluation");
        assert_eq!(out.0, Value::Array(vec![Value::from(1), Value::Bool(true)]));
    }

    #[test]
    fn reader_converts_only_the_requested_entry() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned(r#"let v = property("k999"); v"#, &limits);
        assert_eq!(
            plan.properties,
            ContainerPlan::Skip,
            "readers are not binding inputs"
        );

        fn fixture(fillers: usize) -> Exchange {
            let mut exchange = Exchange::new(Message::default());
            exchange
                .properties
                .insert("k999".to_string(), Value::String("v".to_string()));
            for i in 0..fillers {
                let mut object = serde_json::Map::new();
                object.insert("x".to_string(), Value::from(1));
                object.insert("y".to_string(), Value::from(2));
                exchange
                    .properties
                    .insert(format!("filler_{i}"), Value::Object(object));
            }
            exchange
        }

        let exchange = fixture(999);
        let before = crate::converter::convert_node_visits();
        let computed = eval_planned(&ast, &plan, &limits, &exchange).expect("reader evaluation");
        let computed_delta = crate::converter::convert_node_visits() - before;
        assert_eq!(
            computed_delta, 1,
            "just the requested scalar entry converts"
        );
        assert_eq!(computed.0, Value::String("v".to_string()));

        let before = crate::converter::convert_node_visits();
        eval_forced_full(&ast, &limits, &exchange).expect("forced evaluation");
        let forced_delta = crate::converter::convert_node_visits() - before;
        assert_eq!(
            forced_delta,
            1 + 999 * 3,
            "the all-Full leg converts every filler object (map + two scalars each)"
        );

        let doubled = fixture(2000);
        let before = crate::converter::convert_node_visits();
        eval_planned(&ast, &plan, &limits, &doubled).expect("doubled reader evaluation");
        let doubled_delta = crate::converter::convert_node_visits() - before;
        assert_eq!(
            doubled_delta, 1,
            "the retained view conversion does not grow with the fixture"
        );
    }

    #[test]
    fn reader_reachable_from_a_coerced_string_reads_a_skipped_container() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned(r#"["k"].map("property")"#, &limits);
        assert_eq!(plan.properties, ContainerPlan::Skip);
        assert_eq!(plan.headers, ContainerPlan::Skip);
        assert_eq!(plan.body, ContainerPlan::Skip);

        let mut exchange = Exchange::new(Message::default());
        exchange
            .properties
            .insert("k".to_string(), Value::from(100));

        let before = crate::converter::convert_node_visits();
        let out = eval_planned(&ast, &plan, &limits, &exchange).expect("coerced reader evaluation");
        let delta = crate::converter::convert_node_visits() - before;

        assert_eq!(
            out.0,
            Value::Array(vec![Value::from(100)]),
            "the coerced reader answers from the pre-run JSON map"
        );
        assert_eq!(out.3, exchange.properties);
        assert_eq!(delta, 1, "one conversion answers the reader");

        // Twin: `some` coerces its argument like `map`.
        let (twin_ast, twin_plan) = compile_planned(r#"["k"].some("has_property")"#, &limits);
        assert_eq!(twin_plan.properties, ContainerPlan::Skip);
        assert_eq!(twin_plan.headers, ContainerPlan::Skip);
        assert_eq!(twin_plan.body, ContainerPlan::Skip);

        let before = crate::converter::convert_node_visits();
        let twin = eval_planned(&twin_ast, &twin_plan, &limits, &exchange)
            .expect("coerced presence evaluation");
        let twin_delta = crate::converter::convert_node_visits() - before;
        assert_eq!(twin.0, Value::Bool(true));
        assert_eq!(twin_delta, 0, "containment converts nothing");

        let forced = eval_forced_full(&twin_ast, &limits, &exchange).expect("forced twin");
        assert_eq!(twin.0, forced.0, "presence result matches the all-Full leg");
    }

    #[test]
    fn reader_repeated_reads_convert_once_under_skip() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned(
            r#"let a = ["k"].map("property"); let b = ["k"].map("property"); [a, b]"#,
            &limits,
        );
        assert_eq!(plan.properties, ContainerPlan::Skip);

        let mut object = serde_json::Map::new();
        object.insert("x".to_string(), Value::from(1));
        object.insert("y".to_string(), Value::from(2));
        object.insert("z".to_string(), Value::from(3));
        let stored = Value::Object(object);

        let mut exchange = Exchange::new(Message::default());
        exchange.properties.insert("k".to_string(), stored.clone());

        let before = crate::converter::convert_node_visits();
        let out =
            eval_planned(&ast, &plan, &limits, &exchange).expect("repeated reader evaluation");
        let delta = crate::converter::convert_node_visits() - before;

        let expected = Value::Array(vec![
            Value::Array(vec![stored.clone()]),
            Value::Array(vec![stored]),
        ]);
        assert_eq!(out.0, expected, "both reads return the stored object");
        assert_eq!(
            delta, 4,
            "one retained conversion (map node + three scalars) serves both reads"
        );
    }

    #[test]
    fn script_reader_sees_pre_run_snapshot() {
        let limits = RhaiLimitsConfig::default();
        let (ast, plan) = compile_planned(
            r#"properties.k0 = 1; let old = property("k0"); [old, has_property("k0"), has_property("absent")]"#,
            &limits,
        );

        let mut exchange = Exchange::new(Message::default());
        exchange
            .properties
            .insert("k0".to_string(), Value::from(100));

        let out =
            eval_planned(&ast, &plan, &limits, &exchange).expect("snapshot reader evaluation");
        assert_eq!(
            out.0,
            Value::Array(vec![
                Value::from(100),
                Value::Bool(true),
                Value::Bool(false),
            ]),
            "the reader observes the pre-run value, not the in-script write"
        );
        assert_eq!(
            out.3.get("k0"),
            Some(&Value::from(1)),
            "the write still commits"
        );
    }

    // ── task 1.3: guard-owned handoff and gateless restore ──

    /// The nonempty start state the rollback tests restore to: one property,
    /// one header, and a `Text` body.
    fn nonempty_mutation_exchange() -> Exchange {
        let mut message = Message::new(camel_language_api::Body::Text("orig".to_string()));
        message.set_header("h", Value::String("pre".to_string()));
        let mut exchange = Exchange::new(message);
        exchange.set_property("k0", Value::from(1));
        exchange
    }

    /// The as-of-dispatch state must be back on every non-success exit path.
    fn assert_dispatch_state_restored(exchange: &Exchange) {
        assert_eq!(
            exchange.properties.get("k0"),
            Some(&Value::from(1)),
            "property must be restored to its as-of-dispatch value"
        );
        assert_eq!(
            exchange.input.headers.get("h"),
            Some(&Value::String("pre".to_string())),
            "header must be restored to its as-of-dispatch value"
        );
        assert!(
            matches!(
                &exchange.input.body,
                camel_language_api::Body::Text(text) if text == "orig"
            ),
            "body must be restored to the as-of-dispatch Text variant"
        );
    }

    /// A current-thread runtime for the handoff tests (the guard commit and
    /// the fallback counter both run on this thread).
    fn current_thread_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("current-thread runtime builds")
    }

    #[test]
    fn handoff_performs_no_container_clone_on_success() {
        let lang = RhaiLanguage::new();
        let mut exchange = Exchange::new(Message::default());
        exchange.set_property("k0", Value::from(1));
        let expr = lang
            .create_mutating_expression("properties.k0 = 5;")
            .expect("mutating script compiles");
        let runtime = current_thread_runtime();

        let before = crate::transaction::guard_fallback_clones();
        runtime
            .block_on(expr.evaluate(&mut exchange))
            .expect("the gateless expression evaluates");
        let delta = crate::transaction::guard_fallback_clones() - before;

        assert_eq!(
            delta, 0,
            "the guard handoff must move the originals, never deep-clone them"
        );
        assert_eq!(
            exchange.properties.get("k0"),
            Some(&Value::from(5)),
            "the applied patch must land on the property"
        );
    }

    #[test]
    fn eval_error_restores_containers_without_applying() {
        // tokio 1.54.1 guarantee: the blocking task consumes the closure
        // (dropping its `Arc` captures) before its JoinHandle exposes `Ready`
        // (runtime/blocking/task + task/harness). The guard's `Drop` therefore
        // sees the last `Arc` handle and restores by move — the fallback
        // counter stays 0. The 10-iteration loop proves the reading does not
        // flap 0 <-> 1 under that guarantee.
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression("properties.k0 = 5; no_such_function();")
            .expect("mutating script compiles");
        let runtime = current_thread_runtime();

        for iteration in 0..10 {
            let mut exchange = nonempty_mutation_exchange();
            let before = crate::transaction::guard_fallback_clones();
            let result = runtime.block_on(expr.evaluate(&mut exchange));
            let delta = crate::transaction::guard_fallback_clones() - before;

            assert!(
                result.is_err(),
                "iteration {iteration}: the undefined call must fail the evaluation"
            );
            assert_eq!(
                delta, 0,
                "iteration {iteration}: a clean worker finish restores by move"
            );
            assert_dispatch_state_restored(&exchange);
        }
    }

    // ── task 1.4: gated restore pins, skipped-reader clone floor, refusal parity ──

    /// The gated script assigns all three containers (each one therefore
    /// binds in full) and then parks the worker inside `__eval_gate()` — at
    /// which point the worker provably holds the three container `Arc`s.
    const GATED_MUTATION_SCRIPT: &str =
        r#"properties.k0 = 5; headers["h"] = "changed"; body = "written"; __eval_gate();"#;

    /// Short timeout so the gated dispatch surfaces its deadline promptly.
    fn gated_language() -> RhaiLanguage {
        RhaiLanguage::with_limits(RhaiLimitsConfig {
            execution_timeout_ms: Some(20),
            ..RhaiLimitsConfig::default()
        })
    }

    /// Fixed-iteration wait for the worker to park in `__eval_gate()`.
    ///
    /// A fixed count, never a wall-clock comparison: the loop only bounds how
    /// long the test is willing to wait for the `entered` flag.
    fn wait_for_gate_entered(entered: &AtomicBool) {
        for _ in 0..10_000 {
            if entered.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the gated worker never reported entered");
    }

    #[test]
    fn timeout_restores_containers_without_applying() {
        let lang = gated_language();
        let (expr, handle) = lang
            .create_mutating_expression_with_test_gate(GATED_MUTATION_SCRIPT)
            .expect("gated mutating script compiles");
        let mut exchange = nonempty_mutation_exchange();
        let runtime = current_thread_runtime();

        // `#[async_trait]` already hands back an OWNED pinned box
        // (`Pin<Box<dyn Future + Send>>`): polling needs no extra pinning and
        // dropping it drops the owner, which cancels the dispatch (the guard's
        // `Drop` runs synchronously). `tokio::pin!` would shadow the owner
        // with a `Pin<&mut _>` borrow and therefore would NOT cancel on drop.
        let mut fut = expr.evaluate(&mut exchange);
        let mut polls = 0_u32;
        let first_poll_pending = runtime.block_on(std::future::poll_fn(|cx| {
            polls += 1;
            let polled = std::future::Future::poll(fut.as_mut(), cx);
            std::task::Poll::Ready(matches!(polled, std::task::Poll::Pending))
        }));
        assert_eq!(
            polls, 1,
            "the dispatch proof must read exactly the first poll"
        );
        assert!(
            first_poll_pending,
            "the dispatch must be pending while the worker is gated"
        );

        wait_for_gate_entered(&handle.entered);

        let before = crate::transaction::guard_fallback_clones();
        let error = runtime
            .block_on(fut)
            .expect_err("the execution timeout must surface as an error");
        let delta = crate::transaction::guard_fallback_clones() - before;

        assert!(
            matches!(
                error,
                LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Timeout,
                    ..
                }
            ),
            "expected a timeout eval failure, got {error:?}"
        );
        assert_eq!(
            delta, 3,
            "the parked worker still owns all three Arcs: one counted fallback clone per container"
        );
        assert_dispatch_state_restored(&exchange);

        handle
            .release_tx
            .send(())
            .expect("release the gated worker");
        runtime.shutdown_background();
    }

    #[test]
    fn dropped_future_restores_containers_without_applying() {
        let lang = gated_language();
        let (expr, handle) = lang
            .create_mutating_expression_with_test_gate(GATED_MUTATION_SCRIPT)
            .expect("gated mutating script compiles");
        let mut exchange = nonempty_mutation_exchange();
        let runtime = current_thread_runtime();

        // The `#[async_trait]` future already owns its pinned box; dropping it
        // cancels the dispatch. The worker stays gated and still holds the
        // three container `Arc`s.
        let mut fut = expr.evaluate(&mut exchange);
        let mut polls = 0_u32;
        let first_poll_pending = runtime.block_on(std::future::poll_fn(|cx| {
            polls += 1;
            let polled = std::future::Future::poll(fut.as_mut(), cx);
            std::task::Poll::Ready(matches!(polled, std::task::Poll::Pending))
        }));
        assert_eq!(
            polls, 1,
            "the dispatch proof must read exactly the first poll"
        );
        assert!(
            first_poll_pending,
            "the dispatch must be pending while the worker is gated"
        );

        wait_for_gate_entered(&handle.entered);

        // Dropping the OWNING future cancels it; the worker stays gated and
        // still holds the three container `Arc`s.
        let before = crate::transaction::guard_fallback_clones();
        drop(fut);
        let delta = crate::transaction::guard_fallback_clones() - before;

        assert_eq!(
            delta, 3,
            "a cancelled dispatch clones each container back while the worker holds it"
        );
        assert_dispatch_state_restored(&exchange);

        handle
            .release_tx
            .send(())
            .expect("release the gated worker");
        runtime.shutdown_background();
    }

    #[test]
    fn worker_panic_restores_containers() {
        const PANIC_MUTATION_SCRIPT: &str =
            r#"properties.k0 = 5; headers["h"] = "changed"; body = "written"; __test_panic();"#;
        let lang = RhaiLanguage::new();
        // The hooks register only on a gated expression, so the panic path is
        // driven through the test gate even though it never parks.
        let (expr, _handle) = lang
            .create_mutating_expression_with_test_gate(PANIC_MUTATION_SCRIPT)
            .expect("panicking mutating script compiles");
        let mut exchange = nonempty_mutation_exchange();
        let runtime = current_thread_runtime();

        let before = crate::transaction::guard_fallback_clones();
        let result = runtime.block_on(expr.evaluate(&mut exchange));
        let delta = crate::transaction::guard_fallback_clones() - before;

        assert!(result.is_err(), "the worker panic must surface as an error");
        assert!(
            matches!(
                result,
                Err(LanguageError::EvalFailure {
                    class: ExpressionErrorClass::Runtime,
                    position: None,
                    detail: None,
                })
            ),
            "expected the join-error eval failure arm, got {result:?}"
        );
        assert_eq!(
            delta, 0,
            "the blocking closure drops its Arc captures during unwind: restore by move"
        );
        assert_dispatch_state_restored(&exchange);
    }

    #[test]
    fn skipped_container_is_not_cloned_either() {
        // The reader is reached through rhai's string -> `FnPtr` coercion, not
        // through a container variable, so `properties` stays `Skip`. The plan
        // is recomputed here over the SAME script text the expression runs.
        const SCRIPT: &str = r#"let v = ["k0"].map("property"); headers["h"] = "written"; v[0]"#;

        let limits = RhaiLimitsConfig::default();
        let engine = RhaiLanguage::create_base_engine(&limits);
        let ast = engine.compile(SCRIPT).expect("plan script compiles");
        assert_eq!(
            BindingPlan::compute(&ast).properties,
            ContainerPlan::Skip,
            "a coerced-string reader is not a binding input"
        );

        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(SCRIPT)
            .expect("skipped-reader script compiles");
        let mut exchange = nonempty_mutation_exchange();
        exchange.set_property("k1", Value::from(2));
        let runtime = current_thread_runtime();

        let before = crate::transaction::guard_fallback_clones();
        let result = runtime
            .block_on(expr.evaluate(&mut exchange))
            .expect("the skipped-reader script evaluates");
        let delta = crate::transaction::guard_fallback_clones() - before;

        assert_eq!(
            result,
            Value::from(1),
            "the coerced reader answers from the pre-run property"
        );
        assert_eq!(delta, 0, "a skipped container is not cloned on commit");
        assert_eq!(
            exchange.properties.get("k0"),
            Some(&Value::from(1)),
            "k0 keeps its pre-run value"
        );
        assert_eq!(
            exchange.properties.get("k1"),
            Some(&Value::from(2)),
            "k1 keeps its pre-run value"
        );
        assert_eq!(
            exchange.input.headers.get("h"),
            Some(&Value::String("written".to_string())),
            "the header assignment still commits"
        );
    }

    #[test]
    fn exchange_never_observes_a_partial_transaction() {
        // The header delta validates fine; the property outbound conversion
        // refuses the non-finite float, so the whole transaction is abandoned.
        let script = r#"headers["h"] = "v"; properties["p"] = 0.0 / 0.0;"#;
        let lang = RhaiLanguage::new();
        let expr = lang
            .create_mutating_expression(script)
            .expect("refused-property script compiles");
        let mut exchange = nonempty_mutation_exchange();
        let runtime = current_thread_runtime();

        let before = crate::transaction::guard_fallback_clones();
        let result = runtime.block_on(expr.evaluate(&mut exchange));
        let delta = crate::transaction::guard_fallback_clones() - before;

        match result {
            Err(LanguageError::ConversionError { target, .. }) => assert_eq!(
                target, "property entry",
                "the refusal names the property boundary"
            ),
            other => panic!("expected the non-finite property refusal, got {other:?}"),
        }
        assert_eq!(
            delta, 0,
            "the worker finished before the join resolved: restore by move"
        );

        let mut expected_properties = HashMap::new();
        expected_properties.insert("k0".to_string(), Value::from(1));
        assert_eq!(
            exchange.properties, expected_properties,
            "no property committed and k0 is intact"
        );

        let mut expected_headers = HashMap::new();
        expected_headers.insert("h".to_string(), Value::String("pre".to_string()));
        assert_eq!(
            exchange.input.headers, expected_headers,
            "the valid header delta is not committed without the property side"
        );

        assert!(
            matches!(&exchange.input.body, camel_language_api::Body::Text(text) if text == "orig"),
            "the body is untouched"
        );
    }
}
