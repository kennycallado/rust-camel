//! Public MiniJinja engine module.
//!
//! Extracted from `lib.rs` for reuse by both the inline `Language` SPI and the
//! external `camel-template` Component (ADR-0047 Stage 2). The public
//! [`render`] entry point compiles a `&str` source via the same S5/S7 checks
//! the inline Language applies and renders against a pre-built
//! [`minijinja::Value`] on a blocking thread with a wall-clock timeout.
//!
//! See ADR-0047 §Stage 2 and the `external-template-component` OpenSpec change.

use crate::LimitedWriter;
use crate::autoescape_validator;

use async_trait::async_trait;
use camel_api::{Body, Exchange, Value};
use camel_language_api::{
    ErrorPosition, Expression, ExpressionErrorClass, LanguageError, MinijinjaLimitsConfig,
};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Refusal text for a `Body::Stream` reaching a consuming template operation.
///
/// The `body` context value carries a `minijinja::Error` so only operations
/// that actually consume the body (interpolation, filters, comparison,
/// iteration, member access) fail. Header-only templates and unexecuted
/// branches render normally.
pub(crate) const STREAM_REFUSAL: &str = "minijinja cannot render a Body::Stream directly; add `stream_cache` upstream (crates/camel-processor/src/stream_cache.rs:37-54)";

/// Process-wide counter of [`MinijinjaExpression::compile`] invocations.
///
/// Bumped exactly once per successful compile. Exposed for the regression
/// test that proves [`Expression::evaluate`] does not re-enter `compile`
/// (compile-once invariant — AC8). Production callers should not rely on
/// the value; it is `#[doc(hidden)]` to keep it out of the public surface.
#[doc(hidden)]
#[cfg(test)]
pub(crate) static COMPILE_INVOCATIONS: AtomicUsize = AtomicUsize::new(0);

/// Per-source compile-counter map keyed by the source's `DefaultHasher` hash.
///
/// Used by the regression test to assert compile-once without interference
/// from concurrent tests' compiles (the test uses a unique source string,
/// so its key is private to the test). Like [`COMPILE_INVOCATIONS`], this is
/// `#[doc(hidden)]` and not part of the supported surface.
#[doc(hidden)]
#[cfg(test)]
pub(crate) static COMPILE_INVOCATIONS_BY_SOURCE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<u64, usize>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// Resolved resource limits for a MiniJinja `Environment`.
///
/// Every `Option<_>` from [`MinijinjaLimitsConfig`] is folded to the rust-camel
/// runtime default (per ADR-0011). Values match the spec §4.1 defaults:
///
/// | Field | Default |
/// |---|---|
/// | `max_template_source_size` | 1 MiB |
/// | `max_context_size` | 4 MiB |
/// | `max_output_size` | 4 MiB |
/// | `fuel` | 100,000 |
/// | `max_recursion_depth` | 64 |
/// | `execution_timeout_ms` | 5,000 |
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedLimits {
    pub max_template_source_size: usize,
    pub max_context_size: usize,
    pub max_output_size: usize,
    pub fuel: u64,
    pub max_recursion_depth: u32,
    pub execution_timeout_ms: u64,
}

impl Default for ResolvedLimits {
    /// Spec §4.1 defaults.
    fn default() -> Self {
        Self {
            max_template_source_size: 1 << 20, // 1 MiB
            max_context_size: 4 << 20,         // 4 MiB
            max_output_size: 4 << 20,          // 4 MiB
            fuel: 100_000,
            max_recursion_depth: 64,
            execution_timeout_ms: 5_000,
        }
    }
}

impl ResolvedLimits {
    /// Fold `MinijinjaLimitsConfig` (all-`Option<T>`) to concrete values.
    /// Each field independently uses `unwrap_or(default)` — no cute combinator.
    pub fn from_config(cfg: &MinijinjaLimitsConfig) -> Self {
        let d = Self::default();
        Self {
            max_template_source_size: cfg
                .max_template_source_size
                .unwrap_or(d.max_template_source_size),
            max_context_size: cfg.max_context_size.unwrap_or(d.max_context_size),
            max_output_size: cfg.max_output_size.unwrap_or(d.max_output_size),
            fuel: cfg.fuel.unwrap_or(d.fuel),
            max_recursion_depth: cfg.max_recursion_depth.unwrap_or(d.max_recursion_depth),
            execution_timeout_ms: cfg.execution_timeout_ms.unwrap_or(d.execution_timeout_ms),
        }
    }
}

/// A compiled MiniJinja template. Compile-once, evaluate-many.
///
/// `compile` registers the template into a fresh `Environment<'static>` and
/// stores the environment in an `Arc` so evaluations are cheap and the
/// environment can outlive the `compile` call. `compile_count` is bumped
/// exactly once (during `compile`) and never modified by `evaluate` — this
/// is the load-bearing compile-once invariant (AC8).
#[derive(Debug)]
pub struct MinijinjaExpression {
    env: Arc<minijinja::Environment<'static>>,
    template_name: String,
    /// Used at compile time for the S5 source-size check and at render time
    /// for the S6 output-limit and S9 context-limit guards.
    limits: ResolvedLimits,
    /// Compile-once invariant counter (AC8). Initialised to 1 inside `compile`,
    /// never incremented in `evaluate`.
    compile_count: Arc<AtomicUsize>,
}

impl MinijinjaExpression {
    /// Compile a MiniJinja template into a reusable `Expression`.
    ///
    /// Performs three checks in order:
    /// 1. S5 — source size against `max_template_source_size`.
    /// 2. S7 — autoescape wrapper contract (lexical validator).
    /// 3. minijinja parse/compile (syntax + template registration).
    ///
    /// Configures strict undefined behavior, fuel, and recursion limit on the
    /// fresh environment.
    pub fn compile(source: &str, limits: ResolvedLimits) -> Result<Self, LanguageError> {
        // S5 — source size check
        if source.len() > limits.max_template_source_size {
            return Err(LanguageError::ParseError {
                expr: source.to_string(),
                reason: format!(
                    "template source size {} exceeds limit {}",
                    source.len(),
                    limits.max_template_source_size
                ),
            });
        }

        // S7 — autoescape wrapper contract
        autoescape_validator::validate_autoescape_wrapper(source).map_err(|e| {
            LanguageError::ParseError {
                expr: source.to_string(),
                reason: format!("autoescape wrapper validation failed: {e}"),
            }
        })?;

        // Deterministic template name from source hash (kept stable across
        // re-compiles of the same source within a single process).
        let template_name = template_name_for(source);

        // Fresh environment with strict undefined + configured limits.
        let mut env: minijinja::Environment<'static> = minijinja::Environment::new();
        env.set_undefined_behavior(minijinja::UndefinedBehavior::Strict);
        env.set_fuel(Some(limits.fuel));
        env.set_recursion_limit(limits.max_recursion_depth as usize);

        env.add_template_owned(template_name.clone(), source.to_string())
            .map_err(|e| LanguageError::ParseError {
                expr: source.to_string(),
                reason: e.to_string(),
            })?;

        // A `Body::Stream` is carried as an invalid value. Formatting it must
        // surface our refusal (kind + hint), not a generic "invalid value"
        // rendering. The check is against the static refusal constant only.
        env.set_formatter(move |out, state, value| {
            if value.kind() == minijinja::value::ValueKind::Invalid
                && value.to_string().contains(STREAM_REFUSAL)
            {
                Err(minijinja::Error::new(
                    minijinja::ErrorKind::InvalidOperation,
                    STREAM_REFUSAL,
                ))
            } else {
                minijinja::escape_formatter(out, state, value)
            }
        });

        // Probe counters — see `COMPILE_INVOCATIONS` doc.
        // Compiled out of non-test builds so production `compile` pays
        // ZERO cost for test observability (no atomic bump, no hash, no
        // mutex lock, no HashMap insert).
        #[cfg(test)]
        {
            COMPILE_INVOCATIONS.fetch_add(1, Ordering::Relaxed);
            let key = {
                let mut h = DefaultHasher::new();
                source.hash(&mut h);
                h.finish()
            };
            let mut map = COMPILE_INVOCATIONS_BY_SOURCE
                .lock()
                .expect("compile probe mutex poisoned");
            *map.entry(key).or_insert(0) += 1;
            drop(map);
        }

        Ok(Self {
            env: Arc::new(env),
            template_name,
            limits,
            compile_count: Arc::new(AtomicUsize::new(1)),
        })
    }

    /// Number of times `compile` ran for the given source string (across the
    /// process). Test-only observability. `0` if the source has not been
    /// compiled yet.
    #[doc(hidden)]
    #[cfg(test)]
    pub(crate) fn compile_count_for_source(source: &str) -> usize {
        let key = {
            let mut h = DefaultHasher::new();
            source.hash(&mut h);
            h.finish()
        };
        COMPILE_INVOCATIONS_BY_SOURCE
            .lock()
            .expect("compile probe mutex poisoned")
            .get(&key)
            .copied()
            .unwrap_or(0)
    }

    /// Registered template name (debug/test access).
    pub fn template_name(&self) -> &str {
        &self.template_name
    }

    /// Underlying MiniJinja environment (debug/test access).
    pub fn environment(&self) -> &minijinja::Environment<'static> {
        &self.env
    }

    /// Number of times `compile` ran. Always exactly 1 for a single
    /// `MinijinjaExpression` — `evaluate` never re-compiles.
    pub fn compile_count(&self) -> usize {
        self.compile_count.load(Ordering::Relaxed)
    }
}

/// Deterministic, hash-based template name (avoids user-supplied names in
/// Phase 1 — every inline script is anonymous).
fn template_name_for(source: &str) -> String {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    format!("t{:016x}", hasher.finish())
}

/// Map a MiniJinja render error to a redacted [`LanguageError`].
///
/// `minijinja::Error`'s `Display` can quote rendered data (the value that
/// failed an operation), so only the error kind and the template line are
/// retained. `Error::line()` is 1-based; MiniJinja exposes no column, so the
/// column is reported as `0` ("top of line"), mirroring the rhai mapping.
fn map_render_error(e: &minijinja::Error) -> LanguageError {
    // Our own stream refusal keeps its runtime class and hint (see
    // `STREAM_REFUSAL`), instead of the generic TypeMismatch mapping below.
    if e.kind() == minijinja::ErrorKind::InvalidOperation && e.detail() == Some(STREAM_REFUSAL) {
        return LanguageError::EvalError(STREAM_REFUSAL.to_string());
    }
    let class = match e.kind() {
        minijinja::ErrorKind::SyntaxError => ExpressionErrorClass::Parse,
        minijinja::ErrorKind::UnknownFunction
        | minijinja::ErrorKind::UnknownFilter
        | minijinja::ErrorKind::UnknownTest
        | minijinja::ErrorKind::UnknownMethod => ExpressionErrorClass::FunctionNotFound,
        minijinja::ErrorKind::OutOfFuel => ExpressionErrorClass::Limit,
        minijinja::ErrorKind::InvalidOperation
        | minijinja::ErrorKind::NonPrimitive
        | minijinja::ErrorKind::NonKey => ExpressionErrorClass::TypeMismatch,
        _ => ExpressionErrorClass::Runtime,
    };
    let position = e.line().and_then(|line| {
        u32::try_from(line)
            .ok()
            .map(|line| ErrorPosition { line, column: 0 })
    });
    LanguageError::EvalFailure {
        class,
        position,
        // Static kind description only — never `e.detail()` or the Display.
        detail: Some(e.kind().to_string()),
    }
}

/// Structured failure for the wall-clock render timeout.
fn timeout_failure_error() -> LanguageError {
    LanguageError::EvalFailure {
        class: ExpressionErrorClass::Timeout,
        position: None,
        detail: Some("minijinja execution timeout".to_string()),
    }
}

/// Structured failure for a panicked or cancelled render task.
fn join_failure_error() -> LanguageError {
    LanguageError::EvalFailure {
        class: ExpressionErrorClass::Runtime,
        position: None,
        detail: Some("minijinja render task failed".to_string()),
    }
}

/// Convert rendered bytes to UTF-8, mapping invalid output to a structured
/// conversion failure.
fn rendered_output(buf: Vec<u8>) -> Result<String, LanguageError> {
    String::from_utf8(buf).map_err(|_| LanguageError::EvalFailure {
        class: ExpressionErrorClass::Conversion,
        position: None,
        detail: Some("rendered output is not valid UTF-8".to_string()),
    })
}

#[async_trait]
impl Expression for MinijinjaExpression {
    async fn evaluate(&self, exchange: &Exchange) -> Result<Value, LanguageError> {
        // Inline-only refusal: the shared `build_context_bounded` is also used
        // by the external `camel-template` component, whose contract renders
        // non-UTF-8 bytes lossily (ADR-0047). The inline language instead
        // rejects them deterministically as a conversion failure.
        if let Body::Bytes(b) = &exchange.input.body
            && std::str::from_utf8(b).is_err()
        {
            return Err(LanguageError::ConversionError {
                source_type: "Body::Bytes".into(),
                target: "body".into(),
            });
        }

        // S9: bounded context — measure into io::sink() via LimitedWriter, then
        // build the minijinja::Value directly from the source data.
        let ctx = build_context_bounded(exchange, self.limits.max_context_size)?;

        // Spawn synchronous MiniJinja render onto a blocking thread, with
        // a wall-clock timeout enforced via tokio::time::timeout. The closure
        // operates on the pre-compiled `self.env` (no re-compile on evaluate —
        // AC8 compile-once invariant). The pre-compiled env was registered
        // exactly once in `compile` and validated (S5/S7) at that point.
        let env = Arc::clone(&self.env);
        let name = self.template_name.clone();
        let max_output = self.limits.max_output_size as u64;
        let timeout = std::time::Duration::from_millis(self.limits.execution_timeout_ms);
        let join = tokio::task::spawn_blocking(move || -> Result<String, LanguageError> {
            let tmpl = env.get_template(&name).map_err(|e| map_render_error(&e))?;
            let mut buf = Vec::new();
            let mut writer = LimitedWriter::new(&mut buf, max_output);
            // render_captured_to is the non-deprecated equivalent of
            // render_to_write (deprecated in minijinja 2.18.0). Both take
            // S: Serialize and W: io::Write by value. The returned Captured
            // is dropped — we keep only the bytes already written to `buf`.
            tmpl.render_captured_to(&ctx, &mut writer)
                .map_err(|e| map_render_error(&e))?;
            rendered_output(buf)
        });
        let rendered = match tokio::time::timeout(timeout, join).await {
            Ok(Ok(inner)) => inner?,
            Ok(Err(_)) => {
                return Err(join_failure_error());
            }
            Err(_) => {
                return Err(timeout_failure_error());
            }
        };

        Ok(Value::String(rendered))
    }
}

/// S9: bounded context build. Performs a measurement pass via `serde_json` into
/// a `LimitedWriter` (bound = `max_context_size` bytes) before allocating the
/// `minijinja::Value`. The pre-bound check on `Body::Bytes` exists so the
/// measurement pass never allocates a full body-sized lossy decoded copy —
/// defeating the S9 "no unbounded pre-measurement allocation" rule when bytes
/// alone exceed the limit.
///
/// A `Body::Stream` is not materialised: the measurement pass serializes it as
/// an empty string and the rendered context carries an invalid value that
/// refuses only when a template operation consumes it (see the private
/// `STREAM_REFUSAL` constant).
/// Non-UTF-8 `Body::Bytes` are projected lossily here; the inline
/// `MinijinjaExpression::evaluate` rejects them before calling this helper.
///
/// `pub` so the external `camel-template` Component can reuse the exact
/// same bounded build (ADR-0047 Stage 2 invariant: templates written
/// against the inline language must render identically against the
/// external component, including their security bounds). Duplicating
/// this function is a known regression risk — the Task 4.2 first cut
/// dropped the S9 bound by re-deriving the context shape without it.
pub fn build_context_bounded(
    exchange: &Exchange,
    max_context_size: usize,
) -> Result<minijinja::Value, LanguageError> {
    if let Body::Bytes(b) = &exchange.input.body
        && b.len() > max_context_size
    {
        return Err(LanguageError::EvalError(format!(
            "max-context-size {max_context_size} bytes exceeded (body bytes alone: {})",
            b.len()
        )));
    }

    // Deterministic conversion mapping for non-UTF-8 bytes lives in
    // `MinijinjaExpression::evaluate`, not here: this helper is shared with
    // the external component, which renders such bytes lossily.

    let body_view = BodyAsJson::from(&exchange.input.body);
    let measurement = serde_json::to_writer(
        LimitedWriter::new(std::io::sink(), max_context_size as u64),
        &MeasurementCtx {
            body: &body_view,
            headers: &exchange.input.headers,
            exchange_property: &exchange.properties,
            properties: &exchange.properties,
        },
    );
    measurement.map_err(|_| {
        LanguageError::EvalError(format!(
            "max-context-size {max_context_size} bytes exceeded"
        ))
    })?;

    // Happy path: build the minijinja::Value directly via the serde wrapper.
    // The header/property maps are cloned once per context build (no
    // per-eval borrow is possible into `ContextReader::call`).
    let headers = Arc::new(exchange.input.headers.clone());
    let properties = Arc::new(exchange.properties.clone());
    let reader = |kind: ReaderKind| {
        minijinja::Value::from_object(ContextReader {
            kind,
            headers: Arc::clone(&headers),
            properties: Arc::clone(&properties),
        })
    };
    let map: BTreeMap<String, minijinja::Value> = BTreeMap::from([
        (
            "body".to_string(),
            match &exchange.input.body {
                Body::Stream(_) => minijinja::Value::from(minijinja::Error::new(
                    minijinja::ErrorKind::InvalidOperation,
                    STREAM_REFUSAL,
                )),
                _ => minijinja::Value::from(minijinja::value::Serde(&body_view)),
            },
        ),
        (
            "headers".to_string(),
            minijinja::Value::from(minijinja::value::Serde(&exchange.input.headers)),
        ),
        (
            "exchangeProperty".to_string(),
            minijinja::Value::from(minijinja::value::Serde(&exchange.properties)),
        ),
        (
            "properties".to_string(),
            minijinja::Value::from(minijinja::value::Serde(&exchange.properties)),
        ),
        ("header".to_string(), reader(ReaderKind::Header)),
        ("property".to_string(), reader(ReaderKind::Property)),
        ("has_header".to_string(), reader(ReaderKind::HasHeader)),
        ("has_property".to_string(), reader(ReaderKind::HasProperty)),
    ]);
    Ok(minijinja::Value::from(minijinja::value::Serde(&map)))
}

/// Which exchange map a [`ContextReader`] callable reads.
#[derive(Debug)]
enum ReaderKind {
    Header,
    Property,
    HasHeader,
    HasProperty,
}

/// Callable exposing one of the four `header`/`property`/`has_*` template
/// functions. Holds owned snapshot maps because `Object::call` cannot borrow
/// the exchange.
#[derive(Debug)]
struct ContextReader {
    kind: ReaderKind,
    headers: Arc<HashMap<String, Value>>,
    properties: Arc<HashMap<String, Value>>,
}

impl minijinja::value::Object for ContextReader {
    fn call(
        self: &Arc<Self>,
        _state: &mut minijinja::State<'_, '_>,
        args: &[minijinja::value::Value],
    ) -> Result<minijinja::value::Value, minijinja::Error> {
        let invalid = || {
            minijinja::Error::new(
                minijinja::ErrorKind::InvalidOperation,
                "reader expects one string argument",
            )
        };
        if args.len() != 1 {
            return Err(invalid());
        }
        let key = args[0].as_str().ok_or_else(invalid)?;
        let map = match self.kind {
            ReaderKind::Header | ReaderKind::HasHeader => &self.headers,
            ReaderKind::Property | ReaderKind::HasProperty => &self.properties,
        };
        Ok(match self.kind {
            ReaderKind::HasHeader | ReaderKind::HasProperty => {
                minijinja::Value::from(map.contains_key(key))
            }
            ReaderKind::Header | ReaderKind::Property => match map.get(key) {
                Some(v) => minijinja::Value::from(minijinja::value::Serde(v)),
                None => minijinja::Value::from(()),
            },
        })
    }
}

/// Zero-allocation `&Body` → JSON view. Used for both the S9 measurement
/// pass and the happy-path minijinja::Value build. `Stream` is serialized as
/// an empty string in the measurement pass; the rendered context carries an
/// invalid value instead (see [`STREAM_REFUSAL`]). `Bytes` is pre-bounded by
/// the caller (see `build_context_bounded`) and projected lossily.
struct BodyAsJson<'a> {
    inner: &'a Body,
}

impl<'a> BodyAsJson<'a> {
    fn from(body: &'a Body) -> Self {
        Self { inner: body }
    }
}

impl<'a> serde::Serialize for BodyAsJson<'a> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.inner {
            // Body::Empty renders as an empty string, NOT JSON null.
            // Prior behaviour (serialize_none → JSON null → minijinja
            // stringifies {{ body }} as the literal word "none") leaked
            // the string "none" into HTML/SSR output when a request had
            // an empty body and the template referenced {{ body }}.
            // Reversed by rc-wnqj (coverage audit highest-risk blind spot).
            // Empty string over omit-key: omitting the key would trip
            // UndefinedBehavior::Strict and break common empty-GET requests.
            Body::Empty => s.serialize_str(""),
            Body::Text(t) => s.serialize_str(t),
            Body::Json(v) => v.serialize(s),
            Body::Xml(x) => s.serialize_str(x),
            Body::Bytes(b) => s.serialize_str(&String::from_utf8_lossy(b)),
            // The rendered context never serializes a stream (it carries an
            // invalid value). The measurement pass only needs a placeholder.
            Body::Stream(_) => s.serialize_str(""),
            // Future Body variants cannot be meaningfully serialized into the
            // template context — surface a serializer error instead of guessing.
            _ => Err(<S::Error as serde::ser::Error>::custom(
                "minijinja context: unsupported Body variant",
            )),
        }
    }
}

#[derive(serde::Serialize)]
struct MeasurementCtx<'a> {
    body: &'a BodyAsJson<'a>,
    headers: &'a HashMap<String, Value>,
    #[serde(rename = "exchangeProperty")]
    exchange_property: &'a HashMap<String, Value>,
    properties: &'a HashMap<String, Value>,
}

/// Public MiniJinja render entry point (standalone one-shot helper).
///
/// Compiles `source` via [`MinijinjaExpression::compile`] (applying the same
/// S5 source-size and S7 autoescape-wrapper checks the inline Language uses),
/// then renders against `context` on a blocking thread bounded by
/// `limits.max_output_size` and `limits.execution_timeout_ms`.
///
/// This is the standalone compile+render path kept for reuse by the external
/// `camel-template` Component (Phase 4) and for one-shot entry from any
/// caller that does not need a compile-once [`Expression`] handle. The
/// inline `Language` SPI's [`Expression::evaluate`] does NOT route through
/// this entry point — it renders the pre-compiled `Environment` directly
/// to preserve the compile-once invariant (AC8).
///
/// The returned `String` is the rendered template output; the caller is
/// responsible for any body replacement.
pub async fn render(
    source: &str,
    context: &minijinja::Value,
    limits: ResolvedLimits,
) -> Result<String, LanguageError> {
    let expr = MinijinjaExpression::compile(source, limits)?;
    let env = Arc::clone(&expr.env);
    let name = expr.template_name.clone();
    let max_output = limits.max_output_size as u64;
    let timeout = std::time::Duration::from_millis(limits.execution_timeout_ms);
    // `context` is a borrow whose lifetime is the `render` body's; cloning
    // hands the closure an owned `Value` (cheap — `minijinja::Value` is
    // internally `Arc`-backed, so the clone is a refcount bump for the
    // common variants). The closure must be `'static`, so a borrow cannot
    // be moved into it.
    let context = context.clone();

    let join = tokio::task::spawn_blocking(move || -> Result<String, LanguageError> {
        let tmpl = env.get_template(&name).map_err(|e| map_render_error(&e))?;
        let mut buf = Vec::new();
        let mut writer = LimitedWriter::new(&mut buf, max_output);
        // render_captured_to is the non-deprecated equivalent of
        // render_to_write (deprecated in minijinja 2.18.0). Both take
        // S: Serialize and W: io::Write by value. The returned Captured
        // is dropped — we keep only the bytes already written to `buf`.
        tmpl.render_captured_to(&context, &mut writer)
            .map_err(|e| map_render_error(&e))?;
        rendered_output(buf)
    });

    match tokio::time::timeout(timeout, join).await {
        Ok(Ok(inner)) => inner,
        Ok(Err(_)) => Err(join_failure_error()),
        Err(_) => Err(timeout_failure_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt;
    use std::sync::Arc;
    use std::sync::Mutex;

    use minijinja::value::Object;

    #[tokio::test]
    async fn evaluate_timeout_maps_to_structured_timeout_class() {
        let limits = ResolvedLimits {
            fuel: 100_000_000_000,
            execution_timeout_ms: 50,
            ..Default::default()
        };
        let expr = MinijinjaExpression::compile(
            "{% autoescape \"none\" %}{% for i in range(0, 1000) %}{% for j in range(0, 1000) %}{{ i }}{% endfor %}{% endfor %}{% endautoescape %}",
            limits,
        )
        .expect("compile");
        let result = expr.evaluate(&Exchange::default()).await;
        match result.expect_err("timeout must fire") {
            LanguageError::EvalFailure {
                class: ExpressionErrorClass::Timeout,
                position: None,
                detail: Some(d),
            } => assert_eq!(d, "minijinja execution timeout"),
            other => panic!("expected structured timeout EvalFailure, got: {other:?}"),
        }
    }

    #[derive(Debug)]
    struct ParkedGate(Mutex<std::sync::mpsc::Receiver<()>>);

    impl Object for ParkedGate {
        fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let _ = self.0.lock().expect("parked gate").recv();
            write!(f, "gate")
        }
    }

    #[tokio::test]
    async fn render_timeout_maps_to_structured_timeout_class() {
        const SOURCE: &str = "{% autoescape \"none\" %}{{ ctx }}{% endautoescape %}";
        let (tx, rx) = std::sync::mpsc::channel();
        let gate = ParkedGate(Mutex::new(rx));
        let ctx = minijinja::context! {
            ctx => minijinja::Value::from_object(gate)
        };
        let limits = ResolvedLimits {
            execution_timeout_ms: 50,
            ..Default::default()
        };
        let result = render(SOURCE, &ctx, limits).await;
        match result.expect_err("timeout must fire") {
            LanguageError::EvalFailure {
                class: ExpressionErrorClass::Timeout,
                position: None,
                detail: Some(d),
            } => assert_eq!(d, "minijinja execution timeout"),
            other => panic!("expected structured timeout EvalFailure, got: {other:?}"),
        }
        drop(tx);
    }

    #[derive(Debug)]
    struct PanickingGate;

    impl Object for PanickingGate {
        fn render(self: &Arc<Self>, _f: &mut fmt::Formatter<'_>) -> fmt::Result {
            panic!("gate panic: join-failure test");
        }
    }

    #[tokio::test]
    async fn render_join_failure_maps_to_runtime_static() {
        const SOURCE: &str = "{% autoescape \"none\" %}{{ ctx }}{% endautoescape %}";
        let ctx = minijinja::context! {
            ctx => minijinja::Value::from_object(PanickingGate)
        };
        let result = render(SOURCE, &ctx, ResolvedLimits::default()).await;
        match result.expect_err("join failure must surface") {
            LanguageError::EvalFailure {
                class: ExpressionErrorClass::Runtime,
                position: None,
                detail: Some(d),
            } => assert_eq!(d, "minijinja render task failed"),
            other => panic!("expected structured runtime EvalFailure, got: {other:?}"),
        }
    }

    #[test]
    fn non_utf8_output_maps_to_conversion_static() {
        match rendered_output(vec![0xFF, 0xFE]) {
            Err(LanguageError::EvalFailure {
                class: ExpressionErrorClass::Conversion,
                position: None,
                detail: Some(d),
            }) => assert_eq!(d, "rendered output is not valid UTF-8"),
            other => panic!("expected structured conversion EvalFailure, got: {other:?}"),
        }
    }

    #[test]
    fn template_lookup_error_maps_via_render_error_mapping() {
        let err = map_render_error(&minijinja::Error::new(
            minijinja::ErrorKind::TemplateNotFound,
            "missing",
        ));
        match err {
            LanguageError::EvalFailure {
                class: ExpressionErrorClass::Runtime,
                position: None,
                detail: Some(d),
            } => assert_eq!(d, "template not found"),
            other => panic!("expected structured runtime EvalFailure, got: {other:?}"),
        }
    }
}
