use std::sync::Arc;
use std::time::Duration;

use camel_api::config_instruments::ConfigInstrumentKind;
use camel_api::config_instruments::DeclaredInstrument;
use camel_api::metrics::{AllocatorStat, MetricsCollector};
use prometheus::{CounterVec, HistogramOpts, HistogramVec, Opts, Registry};

mod families;

use families::StaticFamilies;

/// The pre-change hardcoded histogram boundaries, kept as the fallback for
/// histograms that never declared their own buckets.
const DEFAULT_BUCKETS: &[f64] = &[
    0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// Normalize a dynamic metric name for Prometheus: prepend `camel_` if missing,
/// replace invalid chars with `_`, prefix `_` if it starts with a digit.
/// Prometheus names must match `^[a-zA-Z_:][a-zA-Z0-9_:]*$`.
fn normalize_prom_name(name: &str) -> String {
    let prefixed = if name.starts_with("camel_") || name.starts_with("camel.") {
        // already carrying the camel prefix (underscore or dot form); sanitize
        // the dot along with the rest
        name.to_string()
    } else {
        format!("camel_{name}")
    };
    let sanitized: String = prefixed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == ':' {
                c
            } else {
                '_'
            }
        })
        .collect();
    sanitized
}

/// Sort label pairs by key so `with_label_values` (positional) binds correctly
/// regardless of caller order.
fn sort_label_pairs<'a>(labels: &'a [(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut pairs = labels.to_vec();
    pairs.sort_by(|a, b| a.0.cmp(b.0));
    pairs
}

/// Validate a counter value: must be finite, non-negative, and integer-valued.
/// NaN corrupts Prometheus counters in release; negative silently corrupts;
/// fractional values diverge across backends (Prometheus keeps f64, OTel truncates).
fn counter_value_ok(v: f64) -> bool {
    !v.is_nan() && v >= 0.0 && v.fract() == 0.0
}

/// A dynamically-created counter plus the label-keys frozen at first observation.
struct DynCounter {
    cv: CounterVec,
    keys: Vec<String>,
}

/// A dynamically-created histogram plus the label-keys frozen at first observation.
struct DynHistogram {
    hv: HistogramVec,
    keys: Vec<String>,
}

/// Check whether the incoming label keys match the frozen key-set.
fn keys_match(frozen: &[String], incoming: &[(&str, &str)]) -> bool {
    if frozen.len() != incoming.len() {
        return false;
    }
    frozen.iter().zip(incoming.iter()).all(|(f, (k, _))| f == k)
}

/// The Prometheus family behind one context-declared instrument: the family is
/// created and registered eagerly (before any observation) with the declared
/// label keys plus the automatic `route` label, sorted. The creating
/// declaration is kept so a conflicting re-declaration can be told apart from
/// an identical replay.
enum DeclaredFamily {
    /// A declared counter family plus its frozen, sorted label keys.
    Counter {
        cv: CounterVec,
        keys: Vec<String>,
        declaration: DeclaredInstrument,
    },
    /// A declared histogram family (declared buckets) plus its frozen keys.
    Histogram {
        hv: HistogramVec,
        keys: Vec<String>,
        declaration: DeclaredInstrument,
    },
}

impl DeclaredFamily {
    /// The declaration that created this family.
    fn declaration(&self) -> &DeclaredInstrument {
        match self {
            DeclaredFamily::Counter { declaration, .. }
            | DeclaredFamily::Histogram { declaration, .. } => declaration,
        }
    }
}

/// The Prometheus family name generated from a context declaration:
/// `camel_<name>` + the unit suffix, plus `_total` for a counter.
fn generated_prom_name(decl: &DeclaredInstrument) -> String {
    let mut name = format!(
        "{}{}",
        normalize_prom_name(decl.name()),
        decl.unit().prometheus_suffix()
    );
    if decl.kind() == ConfigInstrumentKind::Counter {
        name.push_str("_total");
    }
    name
}

/// Prometheus metrics collector for rust-camel
///
/// This struct implements the `MetricsCollector` trait and exposes metrics
/// in Prometheus format via the `/metrics` endpoint.
pub struct PrometheusMetrics {
    registry: Registry,
    /// The pre-declared families; registration lives in `families`.
    families: StaticFamilies,
    /// Lazy cache for dynamic counters keyed by normalized name.
    /// `None` = tombstone (registration failed; skip silently on subsequent calls).
    dyn_counters: dashmap::DashMap<String, Option<DynCounter>>,
    /// Lazy cache for dynamic histograms keyed by normalized name.
    /// `None` = tombstone (registration failed; skip silently on subsequent calls).
    dyn_histograms: dashmap::DashMap<String, Option<DynHistogram>>,
    /// Boundaries declared before the histogram family is created, keyed by
    /// normalized name.
    declared_buckets: dashmap::DashMap<String, Arc<[f64]>>,
    /// Eagerly registered families for context-declared instruments, keyed by
    /// the raw user name. Declared families live outside the dynamic cap.
    declarations: dashmap::DashMap<String, Arc<DeclaredFamily>>,
    /// Names that have already emitted a `warn!` — dedup so a bad metric
    /// logs once, not per-call (log-flood prevention).
    warned: dashmap::DashSet<String>,
    /// Soft cap on the number of unique dynamic collector names
    /// (counter + histogram) tracked in the DashMaps. Bounds memory growth
    /// from unbounded label-value or name cardinality (rc-0pyv).
    max_dynamic_collectors: usize,
}

impl PrometheusMetrics {
    /// Creates a new PrometheusMetrics instance with all metrics registered.
    ///
    /// # Panics
    ///
    /// Creates a new PrometheusMetrics instance with all metrics registered.
    ///
    /// Static family creation panics only on static-invariant violations —
    /// see `families::register_static_families`.
    pub fn new() -> Self {
        let registry = Registry::new();
        let families = families::register_static_families(&registry);

        Self {
            registry,
            families,
            dyn_counters: dashmap::DashMap::new(),
            dyn_histograms: dashmap::DashMap::new(),
            declared_buckets: dashmap::DashMap::new(),
            declarations: dashmap::DashMap::new(),
            warned: dashmap::DashSet::new(),
            max_dynamic_collectors: 1024,
        }
    }

    /// Returns the soft cap on the number of unique dynamic collector names
    /// (counter + histogram) that this instance will accept. The cap is
    /// independent for counters and histograms.
    pub fn max_dynamic_collectors(&self) -> usize {
        self.max_dynamic_collectors
    }

    /// Builder-style override for the dynamic collector cap. Used to set a
    /// tighter bound in tests or to raise/lower the production default.
    pub fn with_max_dynamic_collectors(mut self, n: usize) -> Self {
        self.max_dynamic_collectors = n;
        self
    }

    /// Returns a reference to the underlying Prometheus registry
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Warn once per normalized name that a bucket declaration was refused
    /// because the name's boundaries were already settled.
    fn warn_bucket_conflict(&self, name: &str, normalized: &str) {
        if self.warned.insert(format!("buckets:{normalized}")) {
            tracing::warn!(
                name,
                "histogram bucket declaration ignored: boundaries for this name \
                 were already settled; restart to change buckets"
            );
        }
    }

    /// Warn once per raw name that a context-declared family could not be
    /// registered; the dynamic path then owns the name.
    fn warn_declaration_failed(&self, name: &str) {
        if self.warned.insert(format!("declaration:{name}")) {
            tracing::warn!(name, "user instrument declaration registration failed");
        }
    }

    /// Clone the declared family for `name`, releasing the map guard before the
    /// caller binds into it.
    fn declared_family(&self, name: &str) -> Option<Arc<DeclaredFamily>> {
        self.declarations.get(name).map(|f| Arc::clone(f.value()))
    }

    /// Warn once per raw name that a declared family was observed with the
    /// wrong kind; the observation is dropped.
    fn warn_kind_mismatch(&self, name: &str, declared: &'static str) {
        if self.warned.insert(format!("kind:{name}")) {
            tracing::warn!(
                name,
                declared,
                "declared instrument kind mismatch; observation dropped"
            );
        }
    }

    /// Warn once per raw name that a declared family was observed with an
    /// unexpected label key-set; the observation is dropped.
    fn warn_declared_key_drift(&self, name: &str) {
        if self.warned.insert(format!("declared-drift:{name}")) {
            tracing::warn!(
                name,
                "declared instrument label arity/key drift; observation dropped"
            );
        }
    }

    /// Gathers all metrics and returns them in Prometheus text format
    pub fn gather(&self) -> String {
        families::render(&self.registry)
    }
}

impl Default for PrometheusMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl MetricsCollector for PrometheusMetrics {
    fn record_exchange_duration(&self, route_id: &str, duration: Duration) {
        let duration_secs = duration.as_secs_f64();
        self.families
            .exchange_duration_seconds
            .with_label_values(&[route_id])
            .observe(duration_secs);
    }

    fn increment_errors(&self, route_id: &str, error_type: &str) {
        self.families
            .errors_total
            .with_label_values(&[route_id, error_type])
            .inc();
    }

    fn increment_exchanges(&self, route_id: &str) {
        self.families
            .exchanges_total
            .with_label_values(&[route_id])
            .inc();
    }

    fn set_queue_depth(&self, queue: &str, depth: usize) {
        self.families
            .queue_depth
            .with_label_values(&[queue])
            .set(depth as f64);
    }

    fn set_pinned_client_cache_size(&self, component: &str, entries: u64) {
        self.families
            .pinned_client_cache_size
            .with_label_values(&[component])
            .set(entries as f64);
    }

    fn increment_pinned_client_cache_hit(&self, component: &str) {
        self.families
            .pinned_client_cache_hits_total
            .with_label_values(&[component])
            .inc();
    }

    fn increment_pinned_client_cache_miss(&self, component: &str) {
        self.families
            .pinned_client_cache_misses_total
            .with_label_values(&[component])
            .inc();
    }

    fn set_allocator_memory(&self, stat: AllocatorStat, bytes: u64) {
        self.families
            .allocator_memory_bytes
            .with_label_values(&[stat.as_str()])
            .set(bytes as f64);
    }

    fn set_master_leadership(&self, lock: &str, leader: bool) {
        self.families
            .master_is_leader
            .with_label_values(&[lock])
            .set(if leader { 1 } else { 0 });
    }

    fn record_circuit_breaker_change(&self, route_id: &str, _from: &str, to: &str) {
        // Map state names to numeric values
        let state_value = |state: &str| -> f64 {
            match state.to_lowercase().as_str() {
                "closed" => 0.0,
                "open" => 1.0,
                "half_open" | "halfopen" => 2.0,
                _ => -1.0, // Unknown state
            }
        };

        // Set the new state
        self.families
            .circuit_breaker_state
            .with_label_values(&[route_id])
            .set(state_value(to));
    }

    fn increment_retry_attempt(&self, scheme: &str, operation: &str) {
        // Label keys are declared alphabetically (operation, scheme), so bind
        // values in that order — the call signature is (scheme, operation).
        self.families
            .retry_attempts_total
            .with_label_values(&[operation, scheme])
            .inc();
    }

    fn increment_circuit_breaker_rejection(&self, route: &str) {
        self.families
            .circuit_breaker_rejections_total
            .with_label_values(&[route])
            .inc();
    }

    fn set_route_state(&self, route: &str, state: &str) {
        // The families module keeps the per-route last-state map, so callers
        // stay one-arg: this sets the new state series to 1 and zeroes the
        // previous one.
        self.families.route_state.set(route, state);
    }

    fn clear_route_state(&self, route: &str) {
        self.families.route_state.remove(route);
    }

    fn record_build_info(&self, version: &str, git_sha: &str) {
        // Label keys are declared alphabetically (git_sha, version), so bind
        // positionally in that order — the call signature is (version, git_sha).
        self.families
            .build_info
            .with_label_values(&[git_sha, version])
            .set(1);
    }

    fn record_uptime(&self, seconds: f64) {
        self.families.uptime_seconds.set(seconds);
    }

    fn record_component_operation(&self, component: &str, operation: &str, outcome: &str) {
        // `outcome` is a closed set ("success" | "failure") enforced by
        // the `ComponentMetrics` facade; label keys are declared
        // alphabetically (component, operation, outcome) — the call
        // signature is already in that order.
        self.families
            .component_operations_total
            .with_label_values(&[component, operation, outcome])
            .inc();
    }

    fn declare_instrument(&self, declaration: &DeclaredInstrument) {
        // The family carries every declared label plus the automatic `route`
        // label, sorted, so positional binding is stable.
        let mut keys: Vec<String> = declaration
            .labels()
            .map(|(label, _)| label.to_string())
            .collect();
        keys.push("route".to_string());
        keys.sort();
        let key_refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        let name = generated_prom_name(declaration);

        // First declaration wins, decided atomically against the map entry: a
        // pure `contains_key` check would leave a check→register→insert window
        // in which two declarations both register (the loser then warns
        // spuriously). The registry never re-enters `declarations`, so holding
        // the entry guard across `register` is safe.
        use dashmap::mapref::entry::Entry;
        match self.declarations.entry(declaration.name().to_string()) {
            Entry::Occupied(o) => {
                if o.get().declaration() != declaration
                    && self
                        .warned
                        .insert(format!("declaration-conflict:{}", declaration.name()))
                {
                    tracing::warn!(
                        name = declaration.name(),
                        "conflicting user instrument declaration ignored; \
                         the first declaration wins"
                    );
                }
            }
            Entry::Vacant(v) => {
                let family = match declaration.kind() {
                    ConfigInstrumentKind::Counter => {
                        let cv = match CounterVec::new(Opts::new(&name, "User counter"), &key_refs)
                        {
                            Ok(cv) => cv,
                            Err(_) => {
                                self.warn_declaration_failed(declaration.name());
                                return;
                            }
                        };
                        match self.registry.register(Box::new(cv.clone())) {
                            Ok(()) => DeclaredFamily::Counter {
                                cv,
                                keys,
                                declaration: declaration.clone(),
                            },
                            Err(_) => {
                                self.warn_declaration_failed(declaration.name());
                                return;
                            }
                        }
                    }
                    ConfigInstrumentKind::Histogram => {
                        let buckets = declaration
                            .buckets()
                            .map(<[f64]>::to_vec)
                            .unwrap_or_else(|| DEFAULT_BUCKETS.to_vec());
                        let hv = match HistogramVec::new(
                            HistogramOpts::new(&name, "User histogram").buckets(buckets),
                            &key_refs,
                        ) {
                            Ok(hv) => hv,
                            Err(_) => {
                                self.warn_declaration_failed(declaration.name());
                                return;
                            }
                        };
                        match self.registry.register(Box::new(hv.clone())) {
                            Ok(()) => DeclaredFamily::Histogram {
                                hv,
                                keys,
                                declaration: declaration.clone(),
                            },
                            Err(_) => {
                                self.warn_declaration_failed(declaration.name());
                                return;
                            }
                        }
                    }
                };

                v.insert(Arc::new(family));
            }
        }
    }

    fn record_counter(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        // Guard value first — cheap check, no cache access needed for bad values.
        if !counter_value_ok(value) {
            if self.warned.insert(name.to_string()) {
                tracing::warn!(
                    name,
                    value,
                    "dynamic counter value rejected (NaN/negative/non-integer); \
                     further rejections for this name will be silent"
                );
            }
            return;
        }

        // Context-declared families bind into the eagerly registered vector:
        // the declared path outranks the dynamic cap and the sanitize warning.
        if let Some(family) = self.declared_family(name) {
            match family.as_ref() {
                DeclaredFamily::Counter { cv, keys, .. } => {
                    let sorted = sort_label_pairs(labels);
                    let values: Vec<&str> = sorted.iter().map(|(_, v)| *v).collect();
                    if keys_match(keys, &sorted) {
                        cv.with_label_values(&values).inc_by(value);
                    } else {
                        self.warn_declared_key_drift(name);
                    }
                }
                DeclaredFamily::Histogram { .. } => {
                    self.warn_kind_mismatch(name, "histogram");
                }
            }
            return;
        }

        let normalized = normalize_prom_name(name);
        if normalized != name && self.warned.insert(format!("sanitize:{name}")) {
            tracing::warn!(name, %normalized, "metric name sanitized for prometheus");
        }
        let sorted = sort_label_pairs(labels);
        let values: Vec<&str> = sorted.iter().map(|(_, v)| *v).collect();

        // Cap check runs BEFORE acquiring the entry guard: calling `len()`
        // while holding an `Entry` would deadlock the DashMap shard. The
        // `contains_key` short-circuit allows updates to already-tracked
        // names even when at cap (defense in depth, not exact enforcement
        // under contention).
        if self.dyn_counters.len() >= self.max_dynamic_collectors
            && !self.dyn_counters.contains_key(&normalized)
        {
            if self.warned.insert(format!("cap:{}", normalized)) {
                tracing::warn!(
                    name,
                    cap = self.max_dynamic_collectors,
                    "dynamic counter cap exceeded; observation dropped"
                );
            }
            return;
        }

        use dashmap::mapref::entry::Entry;
        match self.dyn_counters.entry(normalized.clone()) {
            Entry::Occupied(o) => match o.get() {
                Some(dc) => {
                    if keys_match(&dc.keys, &sorted) {
                        dc.cv.with_label_values(&values).inc_by(value);
                    } else if self.warned.insert(name.to_string()) {
                        tracing::warn!(
                            name,
                            "dynamic counter label arity/key drift; observation dropped \
                             (further drift for this name will be silent)"
                        );
                    }
                }
                None => { /* tombstone — skip silently */ }
            },
            Entry::Vacant(v) => {
                let keys: Vec<String> = sorted.iter().map(|(k, _)| (*k).to_string()).collect();
                let key_refs: Vec<&str> = keys.iter().map(|s| s.as_str()).collect();
                let cv = match CounterVec::new(Opts::new(&normalized, "Dynamic counter"), &key_refs)
                {
                    Ok(cv) => cv,
                    Err(_) => {
                        v.insert(None);
                        if self.warned.insert(name.to_string()) {
                            tracing::warn!(name, "dynamic counter creation failed; tombstoned");
                        }
                        return;
                    }
                };
                match self.registry.register(Box::new(cv.clone())) {
                    Ok(()) => {
                        cv.with_label_values(&values).inc_by(value);
                        v.insert(Some(DynCounter { cv, keys }));
                    }
                    Err(_) => {
                        v.insert(None);
                        if self.warned.insert(name.to_string()) {
                            tracing::warn!(
                                name,
                                "dynamic counter registration failed (possible name collision); \
                                 tombstoned"
                            );
                        }
                    }
                }
            }
        }
    }

    fn declare_histogram(&self, name: &str, buckets: &[f64]) {
        let normalized = normalize_prom_name(name);

        // Read the stored list first, dropping the guard before touching the
        // histogram map: no guard from one map may be held while reading the
        // other. An identical re-declaration (e.g. a reload after
        // observations) must stay silent.
        let stored = self
            .declared_buckets
            .get(&normalized)
            .map(|b| Arc::clone(b.value()));

        if let Some(existing) = stored {
            if existing.as_ref() != buckets {
                self.warn_bucket_conflict(name, &normalized);
            }
            return;
        }

        // No declaration recorded: the family may already exist with the
        // default boundaries (or be a tombstone) — either way the boundaries
        // are settled.
        if self.dyn_histograms.contains_key(&normalized) {
            self.warn_bucket_conflict(name, &normalized);
            return;
        }

        // Single atomic mutation point: the entry decides whether a
        // concurrent declaration settled this name first.
        use dashmap::mapref::entry::Entry;
        let inserted = match self.declared_buckets.entry(normalized.clone()) {
            Entry::Occupied(o) => {
                if o.get().as_ref() != buckets {
                    self.warn_bucket_conflict(name, &normalized);
                }
                false
            }
            Entry::Vacant(v) => {
                v.insert(Arc::from(buckets));
                true
            }
        };

        // Close the race against `record_histogram`: the family may have been
        // created (with the default boundaries) between the `contains_key`
        // check above and this insert. Drop the declaration so the settled
        // family is not misrepresented, and warn.
        if inserted && self.dyn_histograms.contains_key(&normalized) {
            self.declared_buckets.remove(&normalized);
            self.warn_bucket_conflict(name, &normalized);
        }
    }

    fn record_histogram(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        // Histograms only reject NaN (fractional values are legitimate).
        if value.is_nan() {
            if self.warned.insert(name.to_string()) {
                tracing::warn!(
                    name,
                    "dynamic histogram value rejected (NaN); \
                     further NaN for this name will be silent"
                );
            }
            return;
        }

        // Context-declared families bind into the eagerly registered histogram
        // vector, which already carries the declared buckets.
        if let Some(family) = self.declared_family(name) {
            match family.as_ref() {
                DeclaredFamily::Histogram { hv, keys, .. } => {
                    let sorted = sort_label_pairs(labels);
                    let values: Vec<&str> = sorted.iter().map(|(_, v)| *v).collect();
                    if keys_match(keys, &sorted) {
                        hv.with_label_values(&values).observe(value);
                    } else {
                        self.warn_declared_key_drift(name);
                    }
                }
                DeclaredFamily::Counter { .. } => {
                    self.warn_kind_mismatch(name, "counter");
                }
            }
            return;
        }

        let normalized = normalize_prom_name(name);
        if normalized != name && self.warned.insert(format!("sanitize:{name}")) {
            tracing::warn!(name, %normalized, "metric name sanitized for prometheus");
        }
        let sorted = sort_label_pairs(labels);
        let values: Vec<&str> = sorted.iter().map(|(_, v)| *v).collect();

        // Cap check runs BEFORE acquiring the entry guard: calling `len()`
        // while holding an `Entry` would deadlock the DashMap shard. The
        // `contains_key` short-circuit allows updates to already-tracked
        // names even when at cap.
        if self.dyn_histograms.len() >= self.max_dynamic_collectors
            && !self.dyn_histograms.contains_key(&normalized)
        {
            if self.warned.insert(format!("cap:{}", normalized)) {
                tracing::warn!(
                    name,
                    cap = self.max_dynamic_collectors,
                    "dynamic histogram cap exceeded; observation dropped"
                );
            }
            return;
        }

        use dashmap::mapref::entry::Entry;
        // The declared-boundary lookup lives in the `Vacant` arm only: an
        // existing family is already settled, so the `Occupied` path must not
        // read `declared_buckets` or clone an `Arc`. Holding the
        // `dyn_histograms` entry guard while reading `declared_buckets` is
        // safe — `declare_histogram` never holds a declared guard while
        // reading `dyn_histograms`.
        match self.dyn_histograms.entry(normalized.clone()) {
            Entry::Occupied(o) => match o.get() {
                Some(dh) => {
                    if keys_match(&dh.keys, &sorted) {
                        dh.hv.with_label_values(&values).observe(value);
                    } else if self.warned.insert(name.to_string()) {
                        tracing::warn!(
                            name,
                            "dynamic histogram label arity/key drift; observation dropped"
                        );
                    }
                }
                None => { /* tombstone — skip silently */ }
            },
            Entry::Vacant(v) => {
                let buckets: Vec<f64> = self
                    .declared_buckets
                    .get(&normalized)
                    .map(|b| b.value().as_ref().to_vec())
                    .unwrap_or_else(|| DEFAULT_BUCKETS.to_vec());
                let keys: Vec<String> = sorted.iter().map(|(k, _)| (*k).to_string()).collect();
                let key_refs: Vec<&str> = keys.iter().map(|s| s.as_str()).collect();
                let hv = match HistogramVec::new(
                    prometheus::HistogramOpts {
                        common_opts: Opts::new(&normalized, "Dynamic histogram"),
                        buckets,
                    },
                    &key_refs,
                ) {
                    Ok(hv) => hv,
                    Err(_) => {
                        v.insert(None);
                        if self.warned.insert(name.to_string()) {
                            tracing::warn!(name, "dynamic histogram creation failed; tombstoned");
                        }
                        return;
                    }
                };
                match self.registry.register(Box::new(hv.clone())) {
                    Ok(()) => {
                        hv.with_label_values(&values).observe(value);
                        v.insert(Some(DynHistogram { hv, keys }));
                    }
                    Err(_) => {
                        v.insert(None);
                        if self.warned.insert(name.to_string()) {
                            tracing::warn!(
                                name,
                                "dynamic histogram registration failed; tombstoned"
                            );
                        }
                    }
                }
            }
        }
    }
}
#[cfg(test)]
#[path = "tests.rs"]
mod tests;
