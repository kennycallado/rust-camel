//! In-process mock test runner: boots a lean `CamelContext`, loads routes,
//! delivers `direct:` inputs (capturing each producer reply for
//! `expectReply` assertions), settles traffic, and evaluates expectations.
//!
//! Spec: openspec/changes/mock-declarative-testkit (design D3-D7).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use camel_api::{Body, CamelError, Exchange, InFlightGauge, Message};
use camel_component_api::NoOpComponentContext;
use camel_component_direct::DirectComponent;
use camel_component_log::LogComponent;
use camel_component_mock::HeaderMatcher;
use camel_component_mock::MockComponent;
use camel_component_seda::SedaComponent;
use camel_component_timer::TimerComponent;
use camel_core::CamelContext;
use camel_core::cache::MemoryCacheRepository;
use camel_core::claim_check::MemoryClaimCheckRepository;
use camel_core::idempotent::MemoryIdempotentRepository;
use camel_core::intercept::InterceptRules;
use camel_dsl::DiscoveryError;
use noyalib::compat::serde_yaml;
use tokio::sync::Mutex;
use tower::ServiceExt;

use super::beans::{collect_bean_calls, stub_from_decl};
use super::document::{
    ExpectReply, ExpectSet, InputBody, RepositoriesDoc, TestDocError, TestDocument, TestInput,
};

/// Instability budget: stability-mode traffic must quiesce within this
/// window after the quiet window elapses, anchored at route-execution
/// begin. Also the completion-mode default timeout when the document
/// declares no `settle`.
pub(crate) const SETTLE_DEADLINE: Duration = Duration::from_secs(5);
/// Default quiet window when the document declares no `settle`.
const DEFAULT_QUIET: Duration = Duration::from_millis(250);
/// Startup-race retry sleep for `direct:` producer delivery.
const STARTUP_RETRY_SLEEP: Duration = Duration::from_millis(20);
/// Startup-race retry deadline for `direct:` producer delivery.
const STARTUP_RETRY_DEADLINE: Duration = Duration::from_secs(1);
/// SEDA consumer-readiness wait bound. `ctx.start()` returns before
/// Immediate-mode consumers mark themselves active (SPI contract; same
/// race as camel-core's route_interception suite), so an input racing a
/// consumer route's activation observes the producer-side
/// no-active-consumers gate.
const SEDA_READINESS_DEADLINE: Duration = Duration::from_secs(2);
/// Sampling cadence for the SEDA consumer-readiness probe.
const SEDA_READINESS_POLL: Duration = Duration::from_millis(5);

/// Outcome of evaluating one mock endpoint.
pub struct EndpointResult {
    /// Bare mock endpoint name (URI suffix after `mock:`).
    pub endpoint: String,
    /// `Ok(())` when all expectations hold; `Err` carries the failure text.
    pub outcome: Result<(), String>,
    /// Optional PASS-row detail; the `<failure>` row carries the actual
    /// rendered error so the typed diagnostic stays visible; all other rows
    /// `None`.
    pub detail: Option<String>,
}

/// Typed failure of one input delivery attempt: harness faults stay document
/// errors even under `expectFailure`, while pipeline-surfaced errors are
/// classified by [`is_harness_fault`] at the call site.
enum DeliveryError {
    /// Endpoint/producer creation, retry-exhausted startup race,
    /// direct-component absence — always document errors.
    Harness(String),
    /// The pipeline surfaced this error — eligibility decides.
    Route(CamelError),
}

/// Outcome of running one test document.
pub struct TestDocResult {
    /// Per-endpoint evaluation results, in `expects` iteration order.
    pub endpoint_results: Vec<EndpointResult>,
    /// Document-level error (boot, route load, input delivery, settle
    /// timeout). `None` when the document ran to evaluation.
    pub doc_error: Option<String>,
}

/// Boot a lean `CamelContext` with the mock component plus the direct, timer,
/// log, and seda defaults (mirrors camel-test's `build_context`). Returns the
/// context, the shared mock handle used for sampling and assertions, and the
/// shared seda handle used for the consumer-readiness probe.
/// `beans`, when present, threads a stub-bean registry into the builder so
/// `bean:` steps resolve at route-add time. `repo_stubs`, when present,
/// registers the declared repository stubs (cache, idempotent, claim check)
/// after boot so `cache:` steps resolve at route-add time.
async fn boot_context(
    intercepts: Option<InterceptRules>,
    beans: Option<Arc<std::sync::Mutex<camel_bean::BeanRegistry>>>,
    repo_stubs: Option<&RepositoriesDoc>,
) -> Result<(CamelContext, MockComponent, SedaComponent), String> {
    let mut builder = CamelContext::builder();
    if let Some(rules) = intercepts {
        builder = builder.with_intercept_rules(rules);
    }
    if let Some(registry) = beans {
        builder = builder.beans(registry);
    }
    let mut ctx = builder
        .build()
        .await
        .map_err(|e| format!("failed to boot CamelContext: {e}"))?;
    let mock = MockComponent::new();
    ctx.register_component(mock.clone());
    ctx.register_component(DirectComponent::new());
    ctx.register_component(TimerComponent::new());
    ctx.register_component(LogComponent::new());
    let seda = SedaComponent::new();
    ctx.register_component(seda.clone());
    if let Some(stubs) = repo_stubs {
        if let Some(cache) = &stubs.cache {
            for name in cache.keys() {
                ctx.register_cache_repository(
                    name.clone(),
                    Arc::new(MemoryCacheRepository::new(name.clone(), 10_000)),
                )
                .expect("repository stub registration must succeed"); // allow-unwrap
            }
        }
        if let Some(idempotent) = &stubs.idempotent {
            for name in idempotent.keys() {
                ctx.register_idempotent_repository(
                    name.clone(),
                    Arc::new(MemoryIdempotentRepository::new(name.clone())),
                )
                .expect("repository stub registration must succeed"); // allow-unwrap
            }
        }
        if let Some(claim_check) = &stubs.claim_check {
            for name in claim_check.keys() {
                ctx.register_claim_check_repository(
                    name.clone(),
                    Arc::new(MemoryClaimCheckRepository::new(name.clone())),
                )
                .expect("repository stub registration must succeed"); // allow-unwrap
            }
        }
    }
    Ok((ctx, mock, seda))
}

/// Find the nearest ancestor directory of `start` (including `start`
/// itself) that contains a `Camel.toml`.
///
/// The walk is STRICT: only `Camel.toml` marks a root here. This differs
/// from [`crate::commands::plugin::find_camel_root`], which at each
/// ancestor level accepts the nearest marker of either kind (`Camel.toml`
/// OR a workspace `Cargo.toml`). Test documents must resolve
/// `routeFilesFromRoot` against a real Camel project root, so the two
/// walks must not be merged.
pub(crate) fn find_camel_toml_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|dir| dir.join("Camel.toml").exists())
        .map(Path::to_path_buf)
}

/// Load route definitions from the document's route source.
///
/// `routeFilesFromRoot` paths resolve against the nearest ancestor
/// `Camel.toml` directory found by [`find_camel_toml_root`]; no such root
/// is a document error ([`TestDocError::NoProjectRoot`]). `routeFiles`
/// paths resolve relative to `doc_dir`. Both file forms load through the
/// shared discovery pass (`camel_dsl::discover_routes_with_threshold_security_and_env`)
/// once per document, with the unit tier's default stream-cache threshold
/// and default security compile context, and map discovery errors back to
/// the document-error strings the per-file loader used to report. Inline
/// `routes` are re-serialized to YAML and load through the same
/// `camel_dsl::parse_routes_with_env` seam as before.
///
/// All three route sources resolve `${env:}` placeholders through the
/// document `env:` map first (rc-l7m7t), then inline `:-default`s — the
/// ambient environment is never consulted. Typing semantics follow boot
/// (env-int-placeholder-typing): string-valued positions keep string
/// typing, while integer-typed positions carrying a whole-scalar
/// placeholder load through the loader's typed probe (boot parity),
/// including when the document env map supplies the value.
///
/// All three route sources share the tree-walk-first loader semantics of
/// `camel_dsl::interpolate_yaml_source` (rc-93wct boot parity): comments
/// never interpolate, fixture values are never re-scanned as placeholders,
/// and documents that do not survive the YAML round-trip fall back to the
/// legacy whole-text splice.
///
/// Visible to the driver (`commands::test`), which loads routes once to
/// derive the document's tier before running it.
pub(super) async fn load_routes(
    doc: &TestDocument,
    doc_dir: &Path,
) -> Result<Vec<camel_core::RouteDefinition>, String> {
    // The lookup is the document env closure (rc-l7m7t): fixture values
    // first, inline `:-default`s second, ambient never. `doc` is borrowed
    // immutably here, so no clone is needed.
    let lookup = &|name: &str| doc.env.get(name).cloned();
    let file_source: Option<(PathBuf, &Vec<String>)> =
        if let Some(files) = &doc.route_files_from_root {
            let root = find_camel_toml_root(doc_dir).ok_or_else(|| {
                TestDocError::NoProjectRoot {
                    doc_dir: doc_dir.display().to_string(),
                }
                .to_string()
            })?;
            Some((root, files))
        } else {
            doc.route_files
                .as_ref()
                .map(|files| (doc_dir.to_path_buf(), files))
        };

    if let Some((base, files)) = file_source {
        let mut patterns = Vec::with_capacity(files.len());
        let mut original: HashMap<String, String> = HashMap::new();
        for path in files {
            // (a) Anchor join; (b) UTF-8 representability; (c) literal-path
            // gate; (d) metadata pre-check in declared order. All declared
            // files pass these gates before discovery parses anything.
            let full = base.join(path);
            let Some(anchored) = full.to_str() else {
                return Err(format!(
                    "{}: route file path is not valid UTF-8",
                    full.to_string_lossy()
                ));
            };
            if !camel_dsl::discovery::pattern_is_literal(anchored) {
                return Err(format!(
                    "{anchored}: routeFiles entries are literal file paths, not glob patterns"
                ));
            }
            if let Err(e) = std::fs::metadata(&full) {
                return Err(format!(
                    "{anchored}: IO error: Failed to read metadata of {anchored}: {e}"
                ));
            }
            // Record the original anchored spelling for each actual glob
            // match string (glob 0.3.4 collapses a doubled separator). First
            // declared spelling wins on key collision.
            if let Ok(entries) = glob::glob(anchored) {
                for matched in entries.flatten() {
                    original
                        .entry(matched.to_string_lossy().into_owned())
                        .or_insert_with(|| anchored.to_string());
                }
            }
            patterns.push(anchored.to_string());
        }
        camel_dsl::discover_routes_with_threshold_security_and_env(
            &patterns,
            camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD,
            camel_dsl::SecurityCompileContext::default(),
            lookup,
        )
        .map_err(|err| map_discovery_error(err, &original))
    } else if let Some(value) = &doc.routes {
        // `parse_routes_with_env` expects a top-level `routes:` key; wrap
        // the inline value (the array under `routes:`) back into that
        // shape.
        let mut mapping = serde_yaml::Mapping::new();
        mapping.insert("routes", value.clone());
        let text = serde_yaml::to_string(&serde_yaml::Value::Mapping(mapping))
            .map_err(|e| format!("failed to serialize inline routes: {e}"))?;
        // Boot parity: the same typed seam as the file forms (see doc
        // comment above) — integer-typed positions load through the
        // loader's typed probe, string-valued positions keep string
        // typing. The two error arms are distinguished by type.
        match camel_dsl::parse_routes_with_env(&text, lookup) {
            Ok(defs) => Ok(defs),
            Err(camel_dsl::RoutesEnvError::Unresolved(var)) => Err(format!(
                "Environment variable '{var}' not set (required by inline routes)"
            )),
            Err(camel_dsl::RoutesEnvError::Parse(e)) => Err(format!("inline routes: {e}")),
        }
    } else {
        Err("document declares none of routeFiles, routeFilesFromRoot, or routes".to_string())
    }
}

/// Maps a route-discovery error back into the legacy document-error string
/// shape the unit tier reports, building every message from the variant's
/// structured fields and substituting the original anchored path spelling
/// when the declared form differs from discovery's normalized path.
fn map_discovery_error(err: DiscoveryError, original: &HashMap<String, String>) -> String {
    let original_path = |path: &str| -> String {
        original
            .get(path)
            .cloned()
            .unwrap_or_else(|| path.to_string())
    };
    match err {
        DiscoveryError::Env { path, var_name } => {
            let p = original_path(&path);
            format!("{p}: Route error: Environment variable '{var_name}' not set (required by {p})")
        }
        DiscoveryError::Yaml { path, error } => {
            let p = original_path(&path);
            if error.starts_with("Route error: ") {
                format!("{p}: {error} (in {p})")
            } else {
                format!("{p}: {error}")
            }
        }
        DiscoveryError::Io { path, source } => {
            let p = original_path(&path);
            let source_text = source.to_string();
            if source_text.contains("exceeds max") {
                let inner = if path == p {
                    source_text
                } else {
                    source_text.replacen(&format!("`{path}`"), &format!("`{p}`"), 1)
                };
                format!("{p}: IO error: {inner}")
            } else {
                format!("{p}: IO error: Failed to read {p}: {source_text}")
            }
        }
        DiscoveryError::MaterializationFailures { failures } => failures
            .iter()
            .map(|failure| {
                let p = original_path(&failure.path);
                let route = match &failure.route_id {
                    Some(route_id) => format!(", route '{route_id}'"),
                    None => String::new(),
                };
                format!(
                    "{p} (template '{}'{route}): {}",
                    failure.template_ref, failure.error
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        DiscoveryError::MaterializationFailed { path, source } => {
            let p = original_path(&path);
            format!("{p}: {source}")
        }
        DiscoveryError::TemplateSpec { path, error } => {
            let p = original_path(&path);
            format!("{p}: {error}")
        }
        DiscoveryError::DuplicateRouteId { path, route_id } => {
            let p = original_path(&path);
            format!("Duplicate route id '{route_id}' in {p}")
        }
        other => {
            let text = other.to_string();
            match other.path() {
                Some(path) if !path.is_empty() => match original.get(path) {
                    Some(orig) => text.replace(path, orig),
                    None => text,
                },
                _ => text,
            }
        }
    }
}

/// Deliver one input to a `direct:` endpoint, retrying the consumer-startup
/// race, and return the reply exchange the producer received. Harness faults
/// surface as [`DeliveryError::Harness`]; pipeline failures as
/// [`DeliveryError::Route`].
async fn deliver_input(
    ctx: &Arc<Mutex<CamelContext>>,
    input: &TestInput,
) -> Result<Exchange, DeliveryError> {
    let body = match &input.body {
        Some(InputBody::Text(s)) => Body::Text(s.clone()),
        Some(InputBody::Json(v)) => Body::Json(v.clone()),
        None => Body::Empty,
    };
    let mut message = Message::new(body);
    if let Some(headers) = &input.headers {
        for (k, v) in headers {
            message.set_header(k.clone(), v.clone());
        }
    }
    let exchange = Exchange::new(message);

    let deadline = tokio::time::Instant::now() + STARTUP_RETRY_DEADLINE;
    loop {
        let producer = {
            let ctx = ctx.lock().await;
            let producer_ctx = ctx.producer_context();
            let registry = ctx.registry();
            let component = registry.get("direct").ok_or_else(|| {
                DeliveryError::Harness("direct component not registered".to_string())
            })?;
            let endpoint = component.create_endpoint(&input.to, &*ctx).map_err(|e| {
                DeliveryError::Harness(format!("failed to create endpoint {}: {e}", input.to))
            })?;
            endpoint
                .create_producer(Arc::new(NoOpComponentContext), &producer_ctx)
                .map_err(|e| {
                    DeliveryError::Harness(format!(
                        "failed to create producer for {}: {e}",
                        input.to
                    ))
                })?
        };
        match producer.oneshot(exchange.clone()).await {
            Ok(reply) => return Ok(reply),
            Err(e) => {
                // The SEDA producer gate rejects PRE-enqueue but INSIDE the
                // pipeline: steps before it (route-interception divert
                // copies, earlier sends) already executed, so a retry would
                // duplicate their side effects (rc-zjrx). The pre-input
                // readiness probe makes this error unreachable in practice;
                // failing fast here is the accurate outcome when it still
                // fires. The predicate also excludes the seda
                // terminal-config rejections — the multipleConsumers+wait
                // conflict (rc-rif19) and the endpoint config conflict
                // (rc-zovuy) — which likewise fail fast instead of
                // retrying.
                let is_startup_race = camel_component_seda::is_direct_startup_race(&e);
                if is_startup_race {
                    if tokio::time::Instant::now() < deadline {
                        tokio::time::sleep(STARTUP_RETRY_SLEEP).await;
                        continue;
                    }
                    return Err(DeliveryError::Harness(format!(
                        "input to {} failed: {e}",
                        input.to
                    )));
                }
                return Err(DeliveryError::Route(e));
            }
        }
    }
}

/// True when any route consumes from a self-firing source. In the lean
/// registry only `timer:` fires on its own; direct, log, mock, and seda
/// are demand-driven. Timer documents settle by stability (count
/// quiescence over expected endpoints); everything else settles by
/// completion (the in-flight gauge reaching zero). Derived from the same
/// from-URI scan class that collects seda consumer names (settlefix
/// design D3).
fn has_self_firing_consumer(defs: &[camel_core::RouteDefinition]) -> bool {
    defs.iter().any(|def| def.from_uri().starts_with("timer:"))
}

/// Sample every expected endpoint's `received_count` simultaneously. Endpoints
/// absent from the registry at sample time count as 0 (routes may create them
/// late).
async fn sample_counts(mock: &MockComponent, names: &[String]) -> Vec<usize> {
    let mut counts = Vec::with_capacity(names.len());
    for name in names {
        let count = match mock.get_endpoint(name) {
            Some(inner) => inner.received_count().await,
            None => 0,
        };
        counts.push(count);
    }
    counts
}

/// Completion-mode settle (settlefix design D3/D4): wait until the
/// context-global in-flight gauge reads zero, notified by the last claim
/// release. Register-before-check: pin+enable the idle future, then read
/// the count, so a release landing between the two is never missed. The
/// deadline is anchored at settle entry — after input delivery, so
/// delivery time never consumes the settle budget — and takes precedence
/// over idle acceptance: it is checked FIRST at entry and on every wake,
/// so a release racing the deadline resolves too late. Never hangs: every
/// wait is bounded by `sleep_until(deadline)`.
async fn settle_completion(
    gauge: &Arc<InFlightGauge>,
    timeout: Duration,
    settle_entry: Instant,
) -> Result<(), String> {
    let deadline = settle_entry + timeout;
    let deadline_t = tokio::time::Instant::from_std(deadline);
    loop {
        // Deadline precedence FIRST — before any idle acceptance, on the
        // first iteration and on every notification wake alike.
        if Instant::now() >= deadline {
            return Err(format!(
                "settle timeout: no completion notification within {timeout:?}"
            ));
        }
        // Register-before-check: enable the idle future, THEN read the
        // count. `notify_waiters` only wakes waiters registered before the
        // release, so registration must precede the read.
        let mut idle = std::pin::pin!(gauge.idle().notified());
        idle.as_mut().enable();
        if gauge.total() == 0 {
            return Ok(());
        }
        tokio::select! {
            _ = &mut idle => {
                // Last release observed; loop re-checks the deadline,
                // re-enables, and accepts the zero.
            }
            _ = tokio::time::sleep_until(deadline_t) => {
                // Loop re-checks the deadline and errors.
            }
        }
    }
}

/// Stability-mode settle (timer documents; legacy semantics, event-driven
/// — settlefix design D3/D4): wait until every expected endpoint's
/// received-count vector has been unchanged for the quiet window, or fail
/// on the deadline (route start + quiet + instability budget — unchanged
/// formula). Every expected endpoint gets an arrival-notification slot
/// (existing before endpoint creation, so registration never depends on
/// endpoint existence); a sampled change restarts the window, and window
/// expiry re-samples as a backstop so a change no notification observed
/// can only delay the restart, never settle prematurely. Never hangs:
/// every wait is bounded by `sleep_until(min(last_change + quiet,
/// deadline))`.
async fn settle_stability(
    mock: &MockComponent,
    names: &[String],
    quiet: Duration,
    route_started_at: Instant,
) -> Result<(), String> {
    let deadline = route_started_at + quiet + SETTLE_DEADLINE;
    // Clone-shared slots: exist from first request, independent of
    // endpoint creation — including not-yet-created endpoints.
    let slots: Vec<Arc<tokio::sync::Notify>> = names
        .iter()
        .map(|name| mock.ensure_arrival_notify(name))
        .collect();
    let mut last_counts = sample_counts(mock, names).await;
    let mut last_change = Instant::now();
    loop {
        // Deadline precedence FIRST — mirrored from `settle_completion`, on
        // the first iteration and on every wake alike, so a deadline crossed
        // between arrival wakes still errors without another wait.
        if Instant::now() >= deadline {
            return Err(
                "settle timeout: traffic did not quiesce within the 5s instability budget"
                    .to_string(),
            );
        }
        // Register-before-check: enable EVERY expected endpoint's notified
        // future, THEN sample counts. A fresh future per pass — a
        // completed `Notified` never re-fires.
        let mut waiters = Vec::with_capacity(slots.len());
        for slot in &slots {
            let mut notified = Box::pin(slot.notified());
            notified.as_mut().enable();
            waiters.push(notified);
        }
        let counts = sample_counts(mock, names).await;
        if counts != last_counts {
            last_counts = counts;
            last_change = Instant::now();
        }
        let window_end = std::cmp::min(last_change + quiet, deadline);
        let any_arrival = std::future::poll_fn(|cx| {
            for waiter in waiters.iter_mut() {
                if waiter.as_mut().poll(cx).is_ready() {
                    return std::task::Poll::Ready(());
                }
            }
            std::task::Poll::Pending
        });
        tokio::select! {
            _ = any_arrival => {
                // An expected endpoint recorded an arrival; the next pass
                // re-enables and re-samples (the changed sample restarts
                // the window).
            }
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(window_end)) => {
                // Window expiry with no observed arrival. Deadline first,
                // then the backstop re-sample: a change no notification
                // observed restarts the window; an unchanged vector past
                // the quiet window settles.
                let now = Instant::now();
                if now >= deadline {
                    return Err(
                        "settle timeout: traffic did not quiesce within the 5s instability budget"
                            .to_string(),
                    );
                }
                let counts = sample_counts(mock, names).await;
                if counts != last_counts {
                    last_counts = counts;
                    last_change = now;
                } else if now.duration_since(last_change) >= quiet {
                    return Ok(());
                }
            }
        }
    }
}

/// Map a settle failure to the document result shape: a single
/// `<settle>` endpoint-result row — a verdict-class failure the driver
/// counts toward exit 1 — with no document-level error (a settle timeout
/// is a traffic verdict, not a harness fault).
fn settle_failure_result(error: String) -> TestDocResult {
    TestDocResult {
        endpoint_results: vec![EndpointResult {
            endpoint: "<settle>".to_string(),
            outcome: Err(error),
            detail: None,
        }],
        doc_error: None,
    }
}

/// Set expectations on one endpoint from its `ExpectSet`.
fn set_expectations(inner: &camel_component_mock::MockEndpointInner, set: &ExpectSet) {
    if let Some(n) = set.count {
        inner.expect_count(n);
    }
    match (set.min_count, set.max_count) {
        (Some(min), Some(max)) => {
            inner.expect_bound(camel_matchers::CountBound::Range(min as u64, max as u64));
        }
        (Some(m), None) => inner.expect_minimum_count(m),
        (None, Some(max)) => inner.expect_maximum_count(max),
        (None, None) => {}
    }
    if let Some(bodies) = &set.bodies {
        for matcher in bodies {
            inner.expect_body_matcher(matcher.clone());
        }
    }
    if let Some(headers) = &set.headers {
        for (key, matcher) in headers {
            inner.expect_header_matcher(key, matcher.clone());
        }
    }
}

/// Evaluate one endpoint's expectations, returning its [`EndpointResult`].
async fn evaluate_endpoint(mock: &MockComponent, name: &str, set: &ExpectSet) -> EndpointResult {
    match mock.get_endpoint(name) {
        None => EndpointResult {
            endpoint: name.to_string(),
            outcome: Err(format!("endpoint '{name}' not created by any route")),
            detail: None,
        },
        Some(inner) => {
            set_expectations(&inner, set);
            match inner.try_assert_satisfied().await {
                Ok(()) => EndpointResult {
                    endpoint: name.to_string(),
                    outcome: Ok(()),
                    detail: None,
                },
                Err(e) => EndpointResult {
                    endpoint: name.to_string(),
                    outcome: Err(e.to_string()),
                    detail: None,
                },
            }
        }
    }
}

/// Evaluate the `sequence:` arrival-order assertion: collect every
/// arrival at the listed endpoints as `(arrival index, endpoint name)`
/// pairs — a listed endpoint absent from the registry counts as zero
/// arrivals — order them by the component-wide arrival index, and
/// require the name projection to equal the declared list element-wise
/// (arrivals at unlisted endpoints are ignored; a repeated entry
/// matches the endpoint's consecutive arrivals). The first divergence
/// is a verdict-class failure naming position, expected, and actual —
/// symmetric when either side runs out first.
async fn evaluate_sequence(mock: &MockComponent, declared: &[String]) -> EndpointResult {
    // One collection pass per DISTINCT listed endpoint: duplicates in
    // the declared list assert repeated arrivals, not double counting.
    let mut arrivals: Vec<(u64, &str)> = Vec::new();
    let mut listed: Vec<&str> = Vec::new();
    for name in declared {
        let bare = name.as_str();
        if listed.contains(&bare) {
            continue;
        }
        listed.push(bare);
        if let Some(inner) = mock.get_endpoint(bare) {
            for index in inner.get_arrival_indices().await {
                arrivals.push((index, bare));
            }
        }
    }
    // Indices are component-wide and strictly increasing, so the sort
    // yields the filtered complete interleaving of listed arrivals.
    arrivals.sort_unstable_by_key(|&(index, _)| index);
    let positions = declared.len().max(arrivals.len());
    for position in 0..positions {
        let failure = match (declared.get(position), arrivals.get(position)) {
            (Some(expected), Some((_, actual))) if expected == actual => continue,
            (Some(expected), Some((_, actual))) => format!(
                "sequence mismatch at position {position}: expected {expected}, got {actual}"
            ),
            (Some(expected), None) => format!(
                "sequence mismatch at position {position}: expected {expected}, got <no further arrival>"
            ),
            (None, Some((_, actual))) => format!(
                "sequence mismatch at position {position}: expected <end of sequence>, got {actual}"
            ),
            // Unreachable: `positions` is the max of the two lengths, so
            // every index below it is present on at least one side.
            (None, None) => break,
        };
        return EndpointResult {
            endpoint: "<sequence>".to_string(),
            outcome: Err(failure),
            detail: None,
        };
    }
    EndpointResult {
        endpoint: "<sequence>".to_string(),
        outcome: Ok(()),
        detail: None,
    }
}

/// Render a received body for reply failure messages (text verbatim, JSON
/// compactly, other variants via their debug form).
fn render_body(body: &Body) -> String {
    match body {
        Body::Text(s) => s.clone(),
        Body::Json(v) => v.to_string(),
        other => format!("{other:?}"),
    }
}

/// Evaluate one input's `expectReply` against its captured reply exchange.
/// The asserted message is the output message when present, else the input
/// (lean route steps mutate the in-message; none sets `exchange.output`).
/// `body` and `headers` are optional and independent; both evaluate through
/// the mock component's public matcher API (never a CLI-private comparison).
/// Expected headers form a submap of the reply message headers. Failure
/// details are deterministic (sorted keys) so tests can assert substrings.
fn evaluate_reply_expectation(
    expect: &ExpectReply,
    reply: &Exchange,
    label: &str,
) -> EndpointResult {
    let message = reply.output.as_ref().unwrap_or(&reply.input);
    if let Some(matcher) = &expect.body
        && !matcher.matches(&message.body)
    {
        let rendered = format!(
            "reply body mismatch: expected {matcher}, actual {}",
            render_body(&message.body)
        );
        // The note chain (shape note, else first schema violation) is the
        // same one the mock assertion path renders. Matchers without a
        // note keep the message byte-identical to before.
        let detail = match matcher.verdict_note(&message.body) {
            Some(note) => format!("{rendered} ({note})"),
            None => rendered,
        };
        return EndpointResult {
            endpoint: label.to_string(),
            outcome: Err(detail),
            detail: None,
        };
    }
    if let Some(expected_headers) = &expect.headers {
        let mut entries: Vec<(&String, &HeaderMatcher)> = expected_headers.iter().collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        for (key, matcher) in entries {
            let actual = message.headers.get(key);
            if matcher.matches(actual) {
                continue;
            }
            let actual_render = match actual {
                Some(value) => value.to_string(),
                None => "<missing>".to_string(),
            };
            return EndpointResult {
                endpoint: label.to_string(),
                outcome: Err(format!(
                    "reply header mismatch '{key}': expected {matcher}, actual {actual_render}"
                )),
                detail: None,
            };
        }
    }
    EndpointResult {
        endpoint: label.to_string(),
        outcome: Ok(()),
        detail: None,
    }
}

/// Build the stub-bean registry for a document, or `Ok(None)` when the
/// document declares no `beans` block (current behavior: no registry wiring).
///
/// The LEAN-tier pointed error runs FIRST, before the early `Ok(None)`:
/// when the routes invoke a bean that neither the document's `beans:` block
/// covers nor the stub registry supplies, while a `Camel.toml` ancestor
/// declares it under the selected profile section, the LEAN tier refuses
/// with the policy message naming the bean, the config file, the tier rule,
/// and both escapes (declare a stub, run as a scenario document). LEAN SHALL
/// NOT load user beans (mock-testkit).
///
/// The read is LAZY and fail-open: the sealed config load runs only when an
/// uncovered bean call and a `Camel.toml` root coexist, so documents that
/// invoke no uncovered bean, or have no `Camel.toml` ancestor, never touch
/// the file. Every read failure — a non-UTF-8 path, an unreadable file, an
/// unresolved `${env:}` placeholder — silently falls back to today's
/// behavior (the bare route-add `Bean not found`), never a new failure
/// class. Profile is pinned `"default"` and the lookup is the document env
/// closure, so the read is hermetic: ambient `CAMEL_*` never applies.
///
/// Cross-validation runs BEFORE any registry is built: when a declaration
/// carries an explicit `methods` allowlist, every `(name, method)` the routes
/// invoke on that bean must be declared, else
/// [`TestDocError::InvalidBeans`] names the offending method. Each stub's
/// wildcard allowlist is the deduplicated set of methods the routes invoke
/// on that bean.
fn stub_registry(
    doc: &TestDocument,
    defs: &[camel_core::RouteDefinition],
    doc_dir: &Path,
) -> Result<Option<Arc<std::sync::Mutex<camel_bean::BeanRegistry>>>, String> {
    let decls = doc.bean_decls();
    let calls = collect_bean_calls(defs);
    // An uncovered call is one no `beans:` declaration covers (every call is
    // uncovered when the document declares no block at all).
    let uncovered = calls
        .iter()
        .map(|(name, _)| name)
        .find(|name| !decls.is_some_and(|decls| decls.contains_key(*name)));
    if let Some(name) = uncovered
        && let Some(root) = find_camel_toml_root(doc_dir)
    {
        let toml_path = root.join("Camel.toml");
        // Sealed, profile-pinned, document-env lookup: the same loader the
        // FULL boot uses. No `?`: any failure skips the pointed error.
        if let Some(toml_path_str) = toml_path.to_str()
            && let Ok(cfg) =
                camel_config::CamelConfig::from_file_sealed(toml_path_str, "default", &|env_name| {
                    doc.env.get(env_name).cloned()
                })
            && cfg.beans.contains_key(name)
        {
            return Err(format!(
                "bean '{name}' is declared in {}, but the LEAN tier never loads user beans (mock-testkit: LEAN SHALL NOT load user beans); declare a stub bean in the document's beans: block or run it as a scenario document",
                toml_path.display()
            ));
        }
    }
    let Some(decls) = decls else {
        return Ok(None);
    };
    let registry = camel_bean::BeanRegistry::new();
    for (name, decl) in decls {
        if let Some(declared) = decl.methods.as_ref() {
            for (bean_name, method) in &calls {
                if bean_name == name && !declared.contains(method) {
                    return Err(TestDocError::InvalidBeans(format!(
                        "bean {name}: method {method} is not declared"
                    ))
                    .to_string());
                }
            }
        }
        let invoked: Vec<String> = calls
            .iter()
            .filter(|(bean_name, _)| bean_name == name)
            .map(|(_, method)| method.clone())
            .collect();
        registry
            .register(name.clone(), stub_from_decl(name, decl, &invoked))
            .map_err(|e| format!("failed to register bean {name}: {e}"))?;
    }
    Ok(Some(Arc::new(std::sync::Mutex::new(registry))))
}

/// Side-effect-free readiness probe for the SEDA startup race: poll
/// `has_active_consumer` — the same signal the producer-side gate checks —
/// for every endpoint a route CONSUMES from, until all report active or
/// the `SEDA_READINESS_DEADLINE` expires. The probe-then-send discipline
/// (camel-core route_interception, rc-xzc9) adapted without an enqueue:
/// probing with a real exchange would pollute `expects` counts, so the
/// harness polls the activation flag itself instead. Producer-only seda
/// names are never waited on: an endpoint with no consumer route keeps
/// its gate/discard semantics as the document's real outcome. On expiry,
/// delivery proceeds and a genuinely absent consumer surfaces the gate
/// error verbatim as a document error.
async fn await_seda_consumers(seda: &SedaComponent, names: &[String]) {
    if names.is_empty() {
        return;
    }
    let deadline = tokio::time::Instant::now() + SEDA_READINESS_DEADLINE;
    loop {
        if names.iter().all(|name| seda.has_active_consumer(name)) {
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            return;
        }
        tokio::time::sleep(SEDA_READINESS_POLL).await;
    }
}

/// Run the start/deliver/settle/evaluate phases (steps c–f) of one test
/// document against the pre-parsed route definitions. Returns the outcome;
/// the caller is responsible for stopping the context afterwards.
async fn run_phases(
    ctx: &Arc<Mutex<CamelContext>>,
    mock: &MockComponent,
    seda: &SedaComponent,
    doc: &TestDocument,
    defs: Vec<camel_core::RouteDefinition>,
) -> TestDocResult {
    // Seda consumer-route names for the readiness probe; collected before
    // `defs` is consumed by registration. `SedaConfig::from_uri` strips
    // query options so the name matches the endpoint registry key.
    let seda_consumer_names: Vec<String> = defs
        .iter()
        .filter_map(|def| {
            let uri = def.from_uri();
            if uri.starts_with("seda:") {
                camel_component_seda::SedaConfig::from_uri(uri)
                    .ok()
                    .map(|config| config.name)
            } else {
                None
            }
        })
        .collect();

    // Settle mode classification by the same from-URI scan class (design
    // D3): a self-firing consumer (`timer:`) settles by stability;
    // demand-driven documents settle by completion.
    let stability_mode = has_self_firing_consumer(&defs);

    // (c) Register and start routes; anchor the settle deadline at
    // route-execution begin.
    let route_started_at = {
        let mut guard = ctx.lock().await;
        for def in defs {
            if let Err(e) = guard.add_route_definition(def).await {
                return TestDocResult {
                    endpoint_results: vec![],
                    doc_error: Some(format!("failed to add route: {e}")),
                };
            }
        }
        if let Err(e) = guard.start().await {
            return TestDocResult {
                endpoint_results: vec![],
                doc_error: Some(format!("failed to start routes: {e}")),
            };
        }
        Instant::now()
    };

    // (c.5) SEDA consumer-readiness probe: `start()` returns before
    // Immediate-mode consumers activate, so wait out that race BEFORE the
    // single, non-retried input send.
    await_seda_consumers(seda, &seda_consumer_names).await;

    // (d) Deliver inputs, capturing each reply exchange in input order
    // (delivery stays strictly sequential).
    let mut replies: Vec<Exchange> = Vec::with_capacity(doc.inputs.len());
    for input in &doc.inputs {
        match deliver_input(ctx, input).await {
            Ok(reply) => replies.push(reply),
            Err(DeliveryError::Harness(msg)) => {
                return TestDocResult {
                    endpoint_results: vec![],
                    doc_error: Some(msg),
                };
            }
            Err(DeliveryError::Route(e)) => {
                if let Some(expect) = &doc.expect_failure
                    && !is_harness_fault(&e)
                {
                    let row = evaluate_failure_expectation(expect, &e.to_string());
                    return TestDocResult {
                        endpoint_results: vec![row],
                        doc_error: None,
                    };
                }
                return TestDocResult {
                    endpoint_results: vec![],
                    doc_error: Some(format!("input to {} failed: {e}", input.to)),
                };
            }
        }
    }

    // The verdict is decided at delivery time: with all inputs delivered
    // cleanly and an expectFailure declared, fail before settling so no
    // `<settle>` row can appear.
    if doc.expect_failure.is_some() {
        return TestDocResult {
            endpoint_results: vec![EndpointResult {
                endpoint: "<failure>".to_string(),
                outcome: Err("expected the route to fail, but delivery succeeded".to_string()),
                detail: None,
            }],
            doc_error: None,
        };
    }

    // (e) Settle traffic over the union of `expects` keys and `sequence`
    // entries, so sequence-listed endpoints absent from `expects` still
    // quiesce; with no `sequence` the set is exactly the expects keys.
    let mut names: Vec<String> = doc.expects.keys().cloned().collect();
    if let Some(sequence) = &doc.sequence {
        for entry in sequence {
            if !names.contains(entry) {
                names.push(entry.clone());
            }
        }
    }
    // Settle entry anchors the completion-mode deadline AFTER input
    // delivery, so delivery time never consumes the settle budget.
    let settle_entry = Instant::now();
    let settle_outcome = if stability_mode {
        let quiet = doc.settle_duration().unwrap_or(DEFAULT_QUIET);
        settle_stability(mock, &names, quiet, route_started_at).await
    } else {
        let gauge = {
            let guard = ctx.lock().await;
            guard.in_flight_gauge()
        };
        settle_completion(
            &gauge,
            doc.settle_duration().unwrap_or(SETTLE_DEADLINE),
            settle_entry,
        )
        .await
    };
    if let Err(e) = settle_outcome {
        return settle_failure_result(e);
    }

    // (f) Evaluate expectations, then reply assertions in input order.
    // Reply rows reuse the `EndpointResult` shape so the driver prints one
    // PASS/FAIL line per reply and counts them into its summary with no
    // branching; the `endpoint` field holds the reply label
    // (`reply[i] <input.to>`).
    let mut endpoint_results = Vec::with_capacity(doc.expects.len());
    for (name, set) in &doc.expects {
        endpoint_results.push(evaluate_endpoint(mock, name, set).await);
    }
    for (index, (input, reply)) in doc.inputs.iter().zip(&replies).enumerate() {
        if let Some(expect) = input.expect_reply.as_ref() {
            let label = format!("reply[{index}] {}", input.to);
            endpoint_results.push(evaluate_reply_expectation(expect, reply, &label));
        }
    }
    // Sequence assertion: post-settle and post per-endpoint evaluation,
    // same assertion phase; the row reuses the `EndpointResult` shape so
    // the driver prints one PASS/FAIL line (label `<sequence>`) and a
    // mismatch lands in the exit-1 verdict class.
    if let Some(sequence) = &doc.sequence {
        endpoint_results.push(evaluate_sequence(mock, sequence).await);
    }
    TestDocResult {
        endpoint_results,
        doc_error: None,
    }
}

/// Run one test document in-process. Loads routes BEFORE boot (definitions
/// parse once and feed both stub-bean collection and route registration),
/// builds the stub-bean registry when the document declares `beans`, boots
/// the context, runs the phases, then unconditionally stops the context on
/// every exit path after a successful boot (mirrors camel-test's `TestGuard`
/// — prevents doc N's live timers polluting doc N+1 in the multi-doc
/// driver). Returns the outcome plus the shared mock handle (used by callers
/// to sample `received_count` after return, e.g. to prove the context was
/// stopped).
pub async fn run_test_doc(doc: &TestDocument, doc_dir: &Path) -> (TestDocResult, MockComponent) {
    // (b) Load routes before boot: ctx-free, parsed exactly once.
    let defs = match load_routes(doc, doc_dir).await {
        Ok(defs) => defs,
        Err(e) => {
            return (
                TestDocResult {
                    endpoint_results: vec![],
                    doc_error: Some(e),
                },
                MockComponent::new(),
            );
        }
    };
    run_test_doc_with_defs(doc, doc_dir, defs).await
}

/// Run one already-loaded unit-tier document: builds the stub-bean
/// registry when the document declares `beans`, boots the context, runs
/// the phases, then unconditionally stops the context on every exit
/// path after a successful boot (mirrors camel-test's `TestGuard` —
/// prevents doc N's live timers polluting doc N+1 in the multi-doc
/// driver). The driver calls this with the route definitions it loaded
/// for tier derivation, so routes parse exactly once per document.
pub(super) async fn run_test_doc_with_defs(
    doc: &TestDocument,
    doc_dir: &Path,
    defs: Vec<camel_core::RouteDefinition>,
) -> (TestDocResult, MockComponent) {
    // Stub beans: cross-validate and register BEFORE boot so `bean:`
    // steps resolve at route-add time; undeclared methods exit 2 here,
    // not at runtime.
    let beans = match stub_registry(doc, &defs, doc_dir) {
        Ok(beans) => beans,
        Err(e) => {
            return (
                TestDocResult {
                    endpoint_results: vec![],
                    doc_error: Some(e),
                },
                MockComponent::new(),
            );
        }
    };

    let (ctx, mock, seda) =
        match boot_context(doc.intercept_rules(), beans, doc.repository_stubs()).await {
            Ok(booted) => (Arc::new(Mutex::new(booted.0)), booted.1, booted.2),
            Err(e) => {
                return (
                    TestDocResult {
                        endpoint_results: vec![],
                        doc_error: Some(e),
                    },
                    MockComponent::new(),
                );
            }
        };

    let result = run_phases(&ctx, &mock, &seda, doc, defs).await;

    // (g) Mandatory stop on every exit path after a successful boot.
    {
        let mut guard = ctx.lock().await;
        let _ = guard.stop().await;
    }

    (result, mock)
}

#[path = "expect_failure.rs"]
mod expect_failure;
use expect_failure::{evaluate_failure_expectation, is_harness_fault};

#[cfg(test)]
#[path = "runner_tests.rs"]
mod runner_tests;
