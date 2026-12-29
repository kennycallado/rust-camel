//! File-watching hot-reload loop.
//!
//! Watches YAML/JSON route files for changes and triggers pipeline reloads.
//!
//! # Circular dependency avoidance
//!
//! `camel-core` cannot depend on `camel-dsl` (which already depends on
//! `camel-core`). Route discovery is therefore injected via a closure:
//!
//! ```ignore
//! watch_and_reload(dirs, controller, || discover_routes(&patterns)).await?;
//! ```
//!
//! This keeps `camel-core` decoupled while letting `camel-cli` (which has
//! access to both) wire the pieces together.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::{Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;

use camel_api::{CamelError, RuntimeCommand};
use camel_component_api::template_reload::TemplateReloadRegistry;

use crate::context::RuntimeExecutionHandle;
use crate::hot_reload::application::reload::{FunctionReloadContext, ReloadError};
use crate::hot_reload::application::{
    compute_reload_actions_from_runtime_snapshot, execute_reload_actions,
};
use crate::hot_reload::domain::ReloadAction;
use crate::lifecycle::application::route_definition::RouteDefinition;

pub struct ReloadWatcher;

impl ReloadWatcher {
    #[allow(clippy::too_many_arguments)]
    pub async fn watch_and_reload<F, D, P>(
        watch_dirs: Vec<PathBuf>,
        controller: RuntimeExecutionHandle,
        discover_fn: F,
        dev_provider: D,
        publish_script_sources: P,
        shutdown: Option<CancellationToken>,
        drain_timeout: Duration,
        debounce: Duration,
    ) -> Result<(), CamelError>
    where
        F: Fn() -> Result<Vec<RouteDefinition>, CamelError> + Send + Sync + 'static,
        D: Fn() -> Vec<(String, Vec<(PathBuf, DevSourceKind)>)> + Send + Sync + 'static,
        P: Fn(&[String], &[String]) + Send + Sync + 'static,
    {
        watch_and_reload(
            watch_dirs,
            controller,
            discover_fn,
            dev_provider,
            publish_script_sources,
            shutdown,
            drain_timeout,
            debounce,
        )
        .await
    }

    pub fn resolve_watch_dirs(patterns: &[String]) -> Vec<PathBuf> {
        resolve_watch_dirs(patterns)
    }
}

/// Watch directories and reload pipelines when route files or dev-target
/// sources change.
///
/// * `watch_dirs` — route root directories to monitor recursively.
/// * `controller` — live route controller to apply reload actions to.
/// * `discover_fn` — called after each debounced route-file event to load
///   the current set of route definitions from disk. CONTRACT (rc-psohd,
///   e_opus ruling 2026-12-13): the Err Display is logged at WARN
///   (`hot-reload: route discovery failed (reload aborted): {e}`); it MUST
///   NOT carry document text. Production closures flatten through
///   `camel-cli` `flatten_discovery_error`, which emits only the operator
///   path and the fixed snake_case class from the closed
///   `camel_dsl::DiscoveryError::class()` set and logs the full text at
///   DEBUG once.
/// * `dev_provider` — synchronous snapshot of committed dev targets as
///   `(route_id, [(path, kind)])` pairs. Parent directories of every source are
///   watched (non-recursively) so asset edits can trigger a reload: template
///   sources dispatch a per-route template reload, script sources trigger a
///   full reload pass.
/// * `publish_script_sources` — called once after every non-aborted reload pass
///   with the route ids rebuilt and removed by it. The script watch registry
///   promotes staged dependencies for rebuilt routes and drops removed ones.
/// * `shutdown` — optional token; cancel it to stop the watcher gracefully.
///
/// The function runs indefinitely until the channel is closed, the shutdown
/// token is cancelled, or a fatal initialisation error occurs.
///
/// # Errors
///
/// Returns `Err` only on fatal initialisation failure (watcher cannot be
/// created, or a route directory cannot be watched). Per-route reload errors
/// are logged as warnings and do not terminate the loop.
#[allow(clippy::too_many_arguments)]
pub async fn watch_and_reload<F, D, P>(
    watch_dirs: Vec<PathBuf>,
    controller: RuntimeExecutionHandle,
    discover_fn: F,
    dev_provider: D,
    publish_script_sources: P,
    shutdown: Option<CancellationToken>,
    drain_timeout: Duration,
    debounce: Duration,
) -> Result<(), CamelError>
where
    F: Fn() -> Result<Vec<RouteDefinition>, CamelError> + Send + Sync + 'static,
    D: Fn() -> Vec<(String, Vec<(PathBuf, DevSourceKind)>)> + Send + Sync + 'static,
    P: Fn(&[String], &[String]) + Send + Sync + 'static,
{
    watch_and_reload_inner(
        watch_dirs,
        controller,
        discover_fn,
        dev_provider,
        publish_script_sources,
        shutdown,
        drain_timeout,
        debounce,
        None,
        None,
        |handler| {
            Ok(Box::new(RecommendedWatcher::new(
                handler,
                notify::Config::default(),
            )?))
        },
        None,
    )
    .await
}

/// Test-only entry point that exposes the watcher readiness and subscription
/// reconciliation barriers. Production callers use [`watch_and_reload`].
///
/// Available to this crate's unit tests and to downstream integration tests
/// that enable the `test-support` feature. The readiness signal fires after
/// the initial dev-target subscriptions and reconciliation are applied, so a
/// real-filesystem test can await it before its first write.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub async fn watch_and_reload_with_barriers<F, D, P>(
    watch_dirs: Vec<PathBuf>,
    controller: RuntimeExecutionHandle,
    discover_fn: F,
    dev_provider: D,
    publish_script_sources: P,
    shutdown: Option<CancellationToken>,
    drain_timeout: Duration,
    debounce: Duration,
    ready_tx: watch::Sender<bool>,
    reconciliation_tx: watch::Sender<u64>,
) -> Result<(), CamelError>
where
    F: Fn() -> Result<Vec<RouteDefinition>, CamelError> + Send + Sync + 'static,
    D: Fn() -> Vec<(String, Vec<(PathBuf, DevSourceKind)>)> + Send + Sync + 'static,
    P: Fn(&[String], &[String]) + Send + Sync + 'static,
{
    watch_and_reload_inner(
        watch_dirs,
        controller,
        discover_fn,
        dev_provider,
        publish_script_sources,
        shutdown,
        drain_timeout,
        debounce,
        Some(ready_tx),
        Some(reconciliation_tx),
        |handler| {
            Ok(Box::new(RecommendedWatcher::new(
                handler,
                notify::Config::default(),
            )?))
        },
        None,
    )
    .await
}

/// Test-only variant whose factory seam injects saturation scenarios.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn watch_and_reload_with_barriers_and_factory<F, D, P, Fw>(
    watch_dirs: Vec<PathBuf>,
    controller: RuntimeExecutionHandle,
    discover_fn: F,
    dev_provider: D,
    publish_script_sources: P,
    shutdown: Option<CancellationToken>,
    drain_timeout: Duration,
    debounce: Duration,
    ready_tx: watch::Sender<bool>,
    reconciliation_tx: watch::Sender<u64>,
    factory: Fw,
    idle_tx: Option<watch::Sender<(u64, u64)>>,
) -> Result<(), CamelError>
where
    F: Fn() -> Result<Vec<RouteDefinition>, CamelError> + Send + Sync + 'static,
    D: Fn() -> Vec<(String, Vec<(PathBuf, DevSourceKind)>)> + Send + Sync + 'static,
    P: Fn(&[String], &[String]) + Send + Sync + 'static,
    Fw: Fn(
            Box<dyn FnMut(notify::Result<Event>) + Send>,
        ) -> Result<Box<dyn Watcher + Send>, notify::Error>
        + Send
        + Sync
        + 'static,
{
    watch_and_reload_inner(
        watch_dirs,
        controller,
        discover_fn,
        dev_provider,
        publish_script_sources,
        shutdown,
        drain_timeout,
        debounce,
        Some(ready_tx),
        Some(reconciliation_tx),
        factory,
        idle_tx,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn watch_and_reload_inner<F, D, P, Fw>(
    watch_dirs: Vec<PathBuf>,
    controller: RuntimeExecutionHandle,
    discover_fn: F,
    dev_provider: D,
    publish_script_sources: P,
    shutdown: Option<CancellationToken>,
    drain_timeout: Duration,
    debounce: Duration,
    ready_tx: Option<watch::Sender<bool>>,
    reconciliation_tx: Option<watch::Sender<u64>>,
    factory: Fw,
    idle_tx: Option<watch::Sender<(u64, u64)>>,
) -> Result<(), CamelError>
where
    F: Fn() -> Result<Vec<RouteDefinition>, CamelError> + Send + Sync + 'static,
    D: Fn() -> Vec<(String, Vec<(PathBuf, DevSourceKind)>)> + Send + Sync + 'static,
    P: Fn(&[String], &[String]) + Send + Sync + 'static,
    Fw: Fn(
            Box<dyn FnMut(notify::Result<Event>) + Send>,
        ) -> Result<Box<dyn Watcher + Send>, notify::Error>
        + Send
        + Sync
        + 'static,
{
    let (tx, rx) = mpsc::channel::<notify::Result<Event>>(64);
    let overflow_flag = Arc::new(AtomicBool::new(false));
    let overflow_wake = Arc::new(Notify::new());

    let callback_overflow_flag = Arc::clone(&overflow_flag);
    let callback_overflow_wake = Arc::clone(&overflow_wake);
    let mut watcher_box = factory(Box::new(move |res| {
        forward_watch_event(&tx, res, &callback_overflow_flag, &callback_overflow_wake)
    }))
    .map_err(|e| CamelError::RouteError(format!("Failed to create file watcher: {e}")))?;

    if watch_dirs.is_empty() {
        tracing::warn!("hot-reload: no directories to watch");
    }

    let route_roots: Vec<PathBuf> = watch_dirs.iter().map(|dir| normalize_path(dir)).collect();

    for dir in &watch_dirs {
        watcher_box
            .watch(dir, RecursiveMode::Recursive)
            .map_err(|e| {
                CamelError::RouteError(format!("Failed to watch directory {dir:?}: {e}"))
            })?;
        tracing::info!("hot-reload: watching {:?}", dir);
    }

    // Initial dev-target parent subscription. Reconciling from an empty set
    // keeps the initial pass and every later pass on one code path.
    let initial_map = DevTargetMap::from_sources(&dev_provider());
    let mut subscribed: HashSet<PathBuf> = HashSet::new();
    let initial_parents = wanted_dev_parents(&initial_map, &route_roots);
    reconcile_subscriptions(&mut *watcher_box, &mut subscribed, initial_parents.clone());

    // Readiness barrier: signal only after the initial subscriptions AND the
    // initial reconciliation are applied. Real-fs tests await this before any
    // write, so no edit can precede a subscription.
    if let Some(tx) = &reconciliation_tx {
        let _ = tx.send(1);
    }
    if let Some(tx) = &ready_tx {
        let _ = tx.send(true);
    }

    // Re-derivation channel: `run_reload_loop` publishes the wanted parent
    // dirs after every re-derivation; the reconciliation loop below applies
    // them to the watcher.
    let (parents_tx, parents_rx) = watch::channel(initial_parents);

    // Route-file reload pass: discovery + diff + action execution. Returns the
    // ids rebuilt and removed by this pass; early-continue paths abort.
    let discover = Arc::new(discover_fn);
    let reload_pass = {
        let controller = controller.clone();
        move || -> BoxFuture<'static, Result<PassOutcome, CamelError>> {
            let controller = controller.clone();
            let discover = Arc::clone(&discover);
            Box::pin(async move {
                let new_defs = match discover() {
                    Ok(defs) => defs,
                    Err(e) => {
                        // C3 (rc-psohd, e_opus ruling 2026-12-13): class-only
                        // at WARN — the flattened Err Display is produced by
                        // the CLI's `flatten_discovery_error` and carries
                        // ONLY the operator path and the fixed failure class
                        // (see the `discover_fn` contract). The full text is
                        // logged at DEBUG by that flattening point, nowhere
                        // else.
                        tracing::warn!("hot-reload: route discovery failed (reload aborted): {e}");
                        return Ok(PassOutcome::aborted_pass());
                    }
                };

                // Compute the diff from runtime projection route IDs only.
                let runtime_route_ids = match controller.runtime_route_ids().await {
                    Ok(route_ids) => route_ids,
                    Err(err) => {
                        tracing::warn!(
                            error = %err,
                            "hot-reload: failed to list runtime routes; skipping this reload cycle"
                        );
                        return Ok(PassOutcome::aborted_pass());
                    }
                };
                let mut runtime_hashes: HashMap<String, u64> = HashMap::new();
                for id in &runtime_route_ids {
                    if let Some(hash) = controller.route_source_hash(id).await {
                        runtime_hashes.insert(id.clone(), hash);
                    }
                }

                let actions = compute_reload_actions_from_runtime_snapshot(
                    &new_defs,
                    &runtime_route_ids,
                    &|route_id: &str| runtime_hashes.get(route_id).copied(),
                );

                if actions.is_empty() {
                    tracing::debug!("hot-reload: no route changes detected");
                    return Ok(PassOutcome::default());
                }

                tracing::info!("hot-reload: applying {} reload action(s)", actions.len());

                let function_ctx = controller.function_invoker().map(|invoker| {
                    let generation = invoker.begin_reload();
                    FunctionReloadContext {
                        invoker,
                        generation,
                    }
                });
                // Only successfully rebuilt routes are covered by this pass.
                // Skip and Remove do not rebuild, and failed actions leave the
                // prior generation in place, so their assets still need a
                // template dispatch.
                let actions_for_derivation = actions.clone();
                let errors = execute_reload_actions(
                    actions,
                    new_defs,
                    &controller,
                    drain_timeout,
                    function_ctx.as_ref(),
                )
                .await;
                for err in &errors {
                    tracing::warn!(
                        "hot-reload: error on route '{}' ({}): {}",
                        err.route_id,
                        err.action,
                        err.error
                    );
                }
                Ok(PassOutcome {
                    rebuilt: derive_rebuilt_route_ids(&actions_for_derivation, &errors),
                    removed: derive_removed_route_ids(&actions_for_derivation, &errors),
                    aborted: false,
                })
            })
        }
    };

    // Per-route template reload dispatch, bounded by the registry deadline plus
    // the route-drain timeout.
    let dispatch_reload = {
        let controller = controller.clone();
        let shutdown = shutdown.clone();
        move |route_id: &str| -> BoxFuture<'static, Result<(), CamelError>> {
            let controller = controller.clone();
            let shutdown = shutdown.clone();
            let route_id = route_id.to_string();
            Box::pin(async move {
                let bound = reload_dispatch_bound(&route_id, drain_timeout);
                let command = RuntimeCommand::ReloadTemplates {
                    route_id: route_id.clone(),
                    command_id: next_reload_command_id(&route_id),
                    causation_id: None,
                };
                bounded_dispatch(
                    async move {
                        controller
                            .execute_runtime_command(command)
                            .await
                            .map(|_result| ())
                    },
                    bound,
                    shutdown.as_ref(),
                )
                .await
            })
        }
    };

    // Re-derive the dev-target map from the registry on every batch.
    let dev_map_provider = move || DevTargetMap::from_sources(&dev_provider());

    let reload_loop = run_reload_loop(
        rx,
        watch_dirs,
        controller,
        &dev_map_provider,
        &reload_pass,
        &publish_script_sources,
        &dispatch_reload,
        parents_tx,
        shutdown.clone(),
        Arc::clone(&overflow_flag),
        Arc::clone(&overflow_wake),
        debounce,
        idle_tx,
    );
    let reconciliation = run_subscription_reconciliation(
        watcher_box,
        subscribed,
        parents_rx,
        reconciliation_tx,
        shutdown,
    );
    tokio::try_join!(reload_loop, reconciliation)?;
    Ok(())
}

/// Parent directories the watcher must subscribe for a dev-target snapshot.
///
/// Paths are normalized and sorted (deterministic output), and directories
/// already covered by a recursive route-root watch are removed.
fn wanted_dev_parents(map: &DevTargetMap, route_roots: &[PathBuf]) -> Vec<PathBuf> {
    let roots: Vec<PathBuf> = route_roots
        .iter()
        .map(|root| normalize_path(root))
        .collect();
    let mut parents: Vec<PathBuf> = map
        .parent_dirs()
        .into_iter()
        .map(|parent| normalize_path(&parent))
        .filter(|parent| !roots.iter().any(|root| parent.starts_with(root)))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    parents.sort();
    parents
}

/// Publish a parent-dir snapshot after every re-derivation.
///
/// Unchanged snapshots are published too: reconciliation is where failed
/// best-effort subscriptions get retried, so suppressing a snapshot would also
/// suppress those retries.
fn publish_parents(tx: &watch::Sender<Vec<PathBuf>>, map: &DevTargetMap, route_roots: &[PathBuf]) {
    let _ = tx.send(wanted_dev_parents(map, route_roots));
}

/// Add missing dev-target parent subscriptions and (best-effort) drop stale
/// ones. Subscription errors are logged, not fatal: the watcher keeps running
/// with whatever subscriptions it has.
///
/// The `subscribed` set records only *successful* operations, so a failed add
/// is retried on the next reconciliation (the dir is not in the set) and a
/// failed drop is retried too (the dir stays in the set). Successful operations
/// are skipped, which keeps repeated reconciliation cheap.
fn reconcile_subscriptions(
    watcher: &mut dyn Watcher,
    subscribed: &mut HashSet<PathBuf>,
    wanted: Vec<PathBuf>,
) {
    let wanted_set: HashSet<&Path> = wanted.iter().map(PathBuf::as_path).collect();

    for dir in &wanted {
        if subscribed.contains(dir) {
            continue;
        }
        match watcher.watch(dir, RecursiveMode::NonRecursive) {
            Ok(()) => {
                subscribed.insert(dir.clone());
                tracing::info!("hot-reload: watching dev-target dir {:?}", dir);
            }
            Err(e) => {
                tracing::warn!("hot-reload: failed to watch dev-target dir {dir:?}: {e}")
            }
        }
    }

    let stale: Vec<PathBuf> = subscribed
        .iter()
        .filter(|dir| !wanted_set.contains(dir.as_path()))
        .cloned()
        .collect();
    for dir in stale {
        match watcher.unwatch(&dir) {
            Ok(()) => {
                subscribed.remove(&dir);
                tracing::debug!("hot-reload: dropped dev-target subscription {:?}", dir);
            }
            Err(e) => {
                tracing::warn!("hot-reload: failed to drop dev-target dir {dir:?}: {e}")
            }
        }
    }
}

/// Apply every parent-dir snapshot published by [`run_reload_loop`].
async fn run_subscription_reconciliation(
    mut watcher_box: Box<dyn Watcher + Send>,
    mut subscribed: HashSet<PathBuf>,
    mut parents_rx: watch::Receiver<Vec<PathBuf>>,
    reconciliation_tx: Option<watch::Sender<u64>>,
    shutdown: Option<CancellationToken>,
) -> Result<(), CamelError> {
    loop {
        let changed = if let Some(token) = shutdown.as_ref() {
            tokio::select! {
                biased;
                _ = token.cancelled() => return Ok(()),
                changed = parents_rx.changed() => changed,
            }
        } else {
            parents_rx.changed().await
        };

        if changed.is_err() {
            return Ok(());
        }

        let wanted = parents_rx.borrow_and_update().clone();
        reconcile_subscriptions(&mut *watcher_box, &mut subscribed, wanted);
        if let Some(tx) = &reconciliation_tx {
            let next = *tx.borrow() + 1;
            let _ = tx.send(next);
        }
    }
}

/// Sequence for template-reload command ids, mirroring the context lifecycle
/// command-id pattern (`context:{op}:{route_id}:{boot_nonce}:{seq}`).
static RELOAD_COMMAND_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_reload_command_id(route_id: &str) -> String {
    let seq = RELOAD_COMMAND_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("hot-reload:reload-templates:{route_id}:{seq}")
}

/// Dispatch bound for a template reload: the tightest registry deadline for
/// `route_id` plus the route-drain timeout.
fn reload_dispatch_bound(route_id: &str, drain_timeout: Duration) -> Duration {
    let registry_deadline = TemplateReloadRegistry::global()
        .find_all(route_id)
        .iter()
        .map(|target| target.reload_timeout())
        .min()
        .unwrap_or_else(|| Duration::from_millis(5000));
    registry_deadline + drain_timeout
}

/// Run a dispatch future under a hard time bound, biased against shutdown.
///
/// On timeout or cancellation the future is dropped, so a slow reload can
/// never commit late. A cancelled shutdown is reported with the same
/// `TemplateReload("dispatch bound elapsed")` error as a timeout — the caller
/// logs and continues; the outer loop observes the cancel on its next
/// iteration and stops.
pub(crate) async fn bounded_dispatch<F>(
    fut: F,
    bound: Duration,
    shutdown: Option<&CancellationToken>,
) -> Result<(), CamelError>
where
    F: std::future::Future<Output = Result<(), CamelError>>,
{
    let timed = tokio::time::timeout(bound, fut);
    match shutdown {
        Some(token) => {
            tokio::select! {
                biased;
                _ = token.cancelled() => {
                    Err(CamelError::TemplateReload("dispatch bound elapsed".to_string()))
                }
                result = timed => match result {
                    Ok(inner) => inner,
                    Err(_elapsed) => {
                        Err(CamelError::TemplateReload("dispatch bound elapsed".to_string()))
                    }
                },
            }
        }
        None => match timed.await {
            Ok(inner) => inner,
            Err(_elapsed) => Err(CamelError::TemplateReload(
                "dispatch bound elapsed".to_string(),
            )),
        },
    }
}

/// Outcome of one route-file reload pass.
///
/// `rebuilt` drives template dispatch suppression: a rebuilt route's assets are
/// covered by the pass. `removed` lists routes whose `Remove` action executed
/// without error, so the script watch registry can drop them. `aborted` marks a
/// pass that ended before computing a diff (discovery or runtime snapshot
/// failure); an aborted pass must not be published, because it says nothing
/// about which routes still run.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct PassOutcome {
    /// Route ids successfully rebuilt by this pass.
    pub(crate) rebuilt: Vec<String>,
    /// Route ids removed by this pass (successful `Remove` actions only).
    pub(crate) removed: Vec<String>,
    /// `true` when the pass ended early without a diff.
    pub(crate) aborted: bool,
}

impl PassOutcome {
    /// An aborted pass: no diff was computed, so nothing may be published.
    fn aborted_pass() -> Self {
        Self {
            rebuilt: Vec::new(),
            removed: Vec::new(),
            aborted: true,
        }
    }
}

/// Route ids successfully rebuilt by one reload pass.
///
/// `Add`, `Swap` and `Restart` rebuild the route, so their ids are candidates.
/// `Skip` and `Remove` do not rebuild anything. A candidate whose action
/// reported an error is excluded because the failed action left the prior
/// generation in place — its assets still need a template dispatch.
pub(crate) fn derive_rebuilt_route_ids(
    actions: &[ReloadAction],
    errors: &[ReloadError],
) -> Vec<String> {
    let failed: HashSet<&str> = errors.iter().map(|err| err.route_id.as_str()).collect();
    actions
        .iter()
        .filter_map(|action| match action {
            ReloadAction::Swap { route_id }
            | ReloadAction::Restart { route_id }
            | ReloadAction::Add { route_id } => Some(route_id),
            ReloadAction::Skip { .. } | ReloadAction::Remove { .. } => None,
        })
        .filter(|route_id| !failed.contains(route_id.as_str()))
        .cloned()
        .collect()
}

/// Route ids removed by one reload pass.
///
/// Only `Remove` actions count. A `Remove` that reported an error did not stop
/// the route, so it keeps running and its script targets must be retained.
pub(crate) fn derive_removed_route_ids(
    actions: &[ReloadAction],
    errors: &[ReloadError],
) -> Vec<String> {
    let failed: HashSet<&str> = errors.iter().map(|err| err.route_id.as_str()).collect();
    actions
        .iter()
        .filter_map(|action| match action {
            ReloadAction::Remove { route_id } => Some(route_id),
            ReloadAction::Swap { .. }
            | ReloadAction::Restart { .. }
            | ReloadAction::Add { .. }
            | ReloadAction::Skip { .. } => None,
        })
        .filter(|route_id| !failed.contains(route_id.as_str()))
        .cloned()
        .collect()
}

/// Debounced watch loop extracted from [`watch_and_reload`] so tests can drive
/// it with a synthetic event source.
///
/// The loop classifies each debounced batch: route files and script sources run
/// `reload_pass` once, template edits dispatch a per-route template reload, and
/// unrelated events are ignored. A successful, non-aborted pass publishes its
/// [`PassOutcome`] through `publish_script_sources` so the script watch
/// registry can promote or drop per-route script dependencies. On a confirmed
/// overflow (the flag swap at the loop top) the loop instead runs a full rescan
/// pass and conservatively dispatches every surviving route with a registered
/// template/proto reload target.
///
/// Recovery remains unconditional: an overflow always runs a recovery pass.
/// Consecutive recoveries with no classified batch in between are counted; from
/// the sixth consecutive recovery onward each next recovery defers by
/// `max(debounce, 50 ms)`. The pending-rescan flag stays armed across the
/// deferral and is consumed only by the swap that runs the deferred recovery,
/// so a notice arriving during the backoff does not restart the deadline. A
/// classified batch resets the consecutive-recovery count.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_reload_loop(
    mut event_rx: mpsc::Receiver<notify::Result<Event>>,
    route_roots: Vec<PathBuf>,
    _controller: RuntimeExecutionHandle,
    dev_provider: &(dyn Fn() -> DevTargetMap + Send + Sync),
    reload_pass: &(dyn Fn() -> BoxFuture<'static, Result<PassOutcome, CamelError>> + Send + Sync),
    publish_script_sources: &(dyn Fn(&[String], &[String]) + Send + Sync),
    dispatch_reload: &(dyn Fn(&str) -> BoxFuture<'static, Result<(), CamelError>> + Send + Sync),
    parents_tx: watch::Sender<Vec<PathBuf>>,
    shutdown: Option<CancellationToken>,
    overflow_flag: Arc<AtomicBool>,
    overflow_wake: Arc<Notify>,
    debounce: Duration,
    idle_tx: Option<watch::Sender<(u64, u64)>>,
) -> Result<(), CamelError> {
    const MAX_CONSECUTIVE_RECOVERIES: u32 = 5;
    const RECOVERY_BACKOFF_FLOOR: Duration = Duration::from_millis(50);
    let is_cancelled = || shutdown.as_ref().map(|t| t.is_cancelled()).unwrap_or(false);
    let mut dev_map = dev_provider();
    // Lifetime idle sequence and receive watermark: period boundaries reset
    // the per-period ack marker, never these counters, so each re-ack advances
    // the sequence by exactly one and carries the total received-event count.
    let mut idle_seq: u64 = 0;
    let mut received_count: u64 = 0;
    let mut consecutive_recoveries: u32 = 0;
    let mut backoff_warned = false;

    loop {
        if is_cancelled() {
            tracing::debug!("hot-reload: shutdown requested — stopping watcher");
            return Ok(());
        }

        // Single recovery trigger: a confirmed overflow (flag swap) runs one
        // full rescan pass plus a conservative template dispatch. From the
        // sixth consecutive recovery with no classified batch in between, the
        // flag stays armed through a fixed deferral of
        // `max(debounce, RECOVERY_BACKOFF_FLOOR)` and is consumed only by the
        // swap after the sleep completes, so a notice arriving during the
        // backoff cannot extend the deadline.
        let run_recovery = if consecutive_recoveries >= MAX_CONSECUTIVE_RECOVERIES {
            if overflow_flag.load(Ordering::Acquire) {
                let backoff = debounce.max(RECOVERY_BACKOFF_FLOOR);
                if !backoff_warned {
                    tracing::warn!(
                        "hot-reload: overflow recovery deferred after {} consecutive recoveries (threshold {MAX_CONSECUTIVE_RECOVERIES}); backing off by max(debounce, {}ms)",
                        consecutive_recoveries,
                        RECOVERY_BACKOFF_FLOOR.as_millis()
                    );
                    backoff_warned = true;
                } else {
                    tracing::debug!(
                        "hot-reload: overflow recovery deferred after {} consecutive recoveries; backing off by max(debounce, {}ms)",
                        consecutive_recoveries,
                        RECOVERY_BACKOFF_FLOOR.as_millis()
                    );
                }
                let mut cancelled = false;
                tokio::select! {
                    biased;
                    _ = async {
                        if let Some(token) = shutdown.as_ref() {
                            token.cancelled().await
                        } else {
                            std::future::pending::<()>().await
                        }
                    } => {
                        cancelled = true;
                    }
                    _ = tokio::time::sleep(backoff) => {} // allow-test-sleep: production recovery backoff deferral
                }
                if cancelled {
                    tracing::debug!("hot-reload: shutdown requested — stopping watcher");
                    return Ok(());
                }
                overflow_flag.swap(false, Ordering::AcqRel)
            } else {
                false
            }
        } else {
            overflow_flag.swap(false, Ordering::AcqRel)
        };

        if run_recovery {
            let mut rebuilt: HashSet<String> = HashSet::new();
            match reload_pass().await {
                Ok(outcome) => {
                    if !outcome.aborted {
                        publish_script_sources(&outcome.rebuilt, &outcome.removed);
                    }
                    rebuilt = outcome.rebuilt.iter().cloned().collect();
                }
                Err(err) => {
                    tracing::warn!("hot-reload: overflow recovery pass failed: {err}")
                }
            }
            dev_map = dev_provider();
            publish_parents(&parents_tx, &dev_map, &route_roots);
            let pending: BTreeSet<String> = dev_map
                .target_route_ids()
                .into_iter()
                .filter(|id| !rebuilt.contains(id))
                .collect();
            tracing::info!(
                "hot-reload: event overflow — recovery pass dispatching {} target route(s)",
                pending.len()
            );
            dispatch_pending_routes(
                pending,
                &mut dev_map,
                dev_provider,
                &parents_tx,
                &route_roots,
                dispatch_reload,
            )
            .await;
            consecutive_recoveries += 1;
        }

        // Wait for the first classified event through one shared cancellable
        // receive loop. Production (`idle_tx` is `None`) has only the shutdown,
        // receive and wake branches — no timer, no drain, no extra polled
        // branch. The test-only idle seam guards one quiesce-timer branch and
        // its acknowledgment bookkeeping: the timer firing with no received
        // event means the queue stayed empty for the whole quiesce window.
        // Nothing ever calls `try_recv`, so receiving stays cooperative and
        // the select only produces the next message; loop control stays outside
        // so `break`/`continue` are never captured by the select macro.
        let quiesce = Duration::from_millis(50);
        let mut ack_sent = false;
        let mut overflow_exit: bool;
        let mut batch: Vec<(EventClass, Event)> = loop {
            overflow_exit = false;
            let mut overflow_interrupt = false;
            let mut cancelled = false;
            let mut quiesced = false;
            let msg = tokio::select! {
                biased;
                _ = async {
                    if let Some(token) = shutdown.as_ref() {
                        token.cancelled().await
                    } else {
                        std::future::pending::<()>().await
                    }
                } => {
                    cancelled = true;
                    None
                }
                msg = event_rx.recv() => Some(msg),
                _ = overflow_wake.notified() => {
                    if idle_tx.is_some() {
                        ack_sent = false;
                    }
                    overflow_interrupt = overflow_flag.load(Ordering::Acquire);
                    None
                }
                _ = async { tokio::time::sleep(quiesce).await }, if idle_tx.is_some() => { // allow-test-sleep: test-only idle quiesce timer branch, lazily constructed only when idle_tx is Some
                    quiesced = true;
                    None
                }
            };

            if cancelled {
                tracing::debug!("hot-reload: shutdown requested — stopping watcher");
                return Ok(());
            }
            if quiesced {
                if let Some(idle_tx) = idle_tx.as_ref()
                    && !ack_sent
                    && !overflow_flag.load(Ordering::Acquire)
                {
                    idle_seq += 1;
                    let _ = idle_tx.send((idle_seq, received_count));
                    ack_sent = true;
                }
                continue;
            }
            if overflow_interrupt {
                // Flag true: exit batch building with no batch and return
                // to the outer top; the swap there runs recovery.
                overflow_exit = true;
                break Vec::new();
            }
            let Some(msg) = msg else {
                // Flag false: a stale permit from an already-recovered
                // overflow. Resume waiting for an event.
                continue;
            };
            if idle_tx.is_some() {
                ack_sent = false;
            }

            match msg {
                None => return Ok(()), // channel closed — watcher dropped
                Some(Err(e)) => {
                    tracing::warn!("hot-reload: watcher error: {e}");
                }
                Some(Ok(event)) => {
                    received_count += 1;
                    if let Some(class) = classify_event(&event, &dev_map, &route_roots) {
                        break vec![(class, event)];
                    }
                }
            }
        };
        if overflow_exit {
            // Overflow interrupt: no batch to classify; let the outer top
            // observe the flag and run recovery. A genuinely empty batch from
            // any other path must still reach the outer-top swap.
            continue;
        }

        // Drain further events within the debounce window.
        let deadline = tokio::time::Instant::now() + debounce;
        loop {
            let mut overflow_pending = false;
            let mut cancelled = false;
            let received = tokio::select! {
                biased;
                _ = async {
                    if let Some(token) = shutdown.as_ref() {
                        token.cancelled().await
                    } else {
                        std::future::pending::<()>().await
                    }
                } => {
                    cancelled = true;
                    None
                }
                result = tokio::time::timeout_at(deadline, event_rx.recv()) => Some(result),
                _ = overflow_wake.notified() => {
                    overflow_pending = overflow_flag.load(Ordering::Acquire);
                    None
                }
            };

            if cancelled {
                tracing::debug!("hot-reload: shutdown requested — stopping watcher");
                return Ok(());
            }
            if overflow_pending {
                // Flag true: stop draining only. The current batch is
                // processed with its own semantics and the outer-top swap
                // then observes the flag and runs recovery.
                break;
            }
            let Some(received) = received else {
                // Flag false: a stale permit from an already-recovered
                // overflow. Keep the current batch and its original deadline,
                // keep draining.
                continue;
            };

            match received {
                Ok(Some(Ok(event))) => {
                    received_count += 1;
                    if let Some(class) = classify_event(&event, &dev_map, &route_roots) {
                        batch.push((class, event));
                    }
                }
                Ok(Some(Err(e))) => tracing::warn!("hot-reload: watcher error: {e}"),
                Ok(None) => return Ok(()), // channel closed
                Err(_elapsed) => break,    // debounce window expired
            }
        }

        let has_full_pass_trigger = batch
            .iter()
            .any(|(class, _)| matches!(*class, EventClass::RouteFile | EventClass::ScriptSource));
        let mut pending: BTreeSet<String> = BTreeSet::new();
        for (class, event) in &batch {
            if *class == EventClass::DevTarget {
                for path in &event.paths {
                    pending.extend(dev_map.routes_for(path));
                }
            }
        }

        let mut rebuilt: HashSet<String> = HashSet::new();
        // A classified batch breaks any consecutive-overflow recovery streak.
        consecutive_recoveries = 0;
        backoff_warned = false;
        if has_full_pass_trigger {
            tracing::info!("hot-reload: file change detected — reloading routes");
            match reload_pass().await {
                Ok(outcome) => {
                    rebuilt = outcome.rebuilt.iter().cloned().collect();
                    // An aborted pass computed no diff, so it says nothing
                    // about which routes still run: publishing it would let the
                    // registry react to a phantom empty outcome.
                    if !outcome.aborted {
                        publish_script_sources(&outcome.rebuilt, &outcome.removed);
                    }
                }
                Err(err) => tracing::warn!("hot-reload: reload pass failed: {err}"),
            }
            // Re-derive after the route pass: a rebuilt route's assets are
            // covered by the pass; surviving target routes still dispatch.
            dev_map = dev_provider();
            publish_parents(&parents_tx, &dev_map, &route_roots);
        } else {
            tracing::info!(
                "hot-reload: dev target change detected — dispatching {} target route(s)",
                pending.len()
            );
            dev_map = dev_provider();
            publish_parents(&parents_tx, &dev_map, &route_roots);
        }

        // Dispatch only pending routes that were not successfully rebuilt and
        // still declare a target in the refreshed map.
        pending.retain(|route_id| !rebuilt.contains(route_id) && dev_map.has_targets_for(route_id));
        dispatch_pending_routes(
            pending,
            &mut dev_map,
            dev_provider,
            &parents_tx,
            &route_roots,
            dispatch_reload,
        )
        .await;
    }
}

/// Dispatch per-route template reloads for an explicit candidate set.
///
/// Callers pass their own event-scoped or recovery-derived candidates; the set
/// is never recomputed from global state. After each committed dispatch the
/// dev-target map is re-derived and its parent dirs published so the wrapper
/// can reconcile subscriptions immediately.
async fn dispatch_pending_routes(
    pending: BTreeSet<String>,
    dev_map: &mut DevTargetMap,
    dev_provider: &(dyn Fn() -> DevTargetMap + Send + Sync),
    parents_tx: &watch::Sender<Vec<PathBuf>>,
    route_roots: &[PathBuf],
    dispatch_reload: &(dyn Fn(&str) -> BoxFuture<'static, Result<(), CamelError>> + Send + Sync),
) {
    for route_id in pending {
        match dispatch_reload(route_id.as_str()).await {
            Ok(()) => {
                // A committed reload may change the route's dependency
                // closure (for example a template now includes a file from
                // a new directory), so re-derive and let the wrapper
                // reconcile subscriptions right away. Publishing per
                // commit means a later pending route that stalls can no
                // longer delay an earlier route's new parents.
                *dev_map = dev_provider();
                publish_parents(parents_tx, dev_map, route_roots);
            }
            Err(err) => {
                tracing::warn!("hot-reload: reload dispatch failed for route '{route_id}': {err}");
            }
        }
    }
}

/// Classification outcome for a single notify event.
///
/// `None` (no class) is the ignore outcome: the event matches neither a
/// dev-target source nor a route file.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventClass {
    /// YAML/JSON route definition under a configured route root.
    RouteFile,
    /// Any template asset (template, proto, include, …) declared by a reload
    /// target. Dispatched per route as `ReloadTemplates`.
    DevTarget,
    /// Script file (`.rhai`, `.js`, …) declared as a route script source.
    /// Triggers a full reload pass so the DSL can re-read the file.
    ScriptSource,
}

/// Kind of a watched dev source.
///
/// Templates are reloaded per route (`ReloadTemplates`); scripts feed the
/// script watch registry and trigger a full route reload pass so discovery
/// re-reads the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DevSourceKind {
    /// Template/proto/include asset owned by a template reload target.
    Template,
    /// Script file read by a route's `script:` step (and friends).
    Script,
}

/// Path → route-id edges for one snapshot of committed dev-target sources,
/// split by [`DevSourceKind`].
///
/// Paths are normalized on insert and lookup (see [`normalize_path`]) so a
/// relative source and an absolute event path for the same file compare equal.
/// Template accessors (`contains_path`, `routes_for`, `has_targets_for`) only
/// see template entries; `script_routes_for` only sees script entries.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Default, Clone)]
pub(crate) struct DevTargetMap {
    template_path_to_routes: HashMap<PathBuf, HashSet<String>>,
    script_path_to_routes: HashMap<PathBuf, HashSet<String>>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl DevTargetMap {
    /// Build the map from `(route_id, (path, kind))` pairs.
    pub(crate) fn from_sources(sources: &[(String, Vec<(PathBuf, DevSourceKind)>)]) -> Self {
        let mut map = Self::default();
        for (route_id, paths) in sources {
            for (path, kind) in paths {
                let by_path = match kind {
                    DevSourceKind::Template => &mut map.template_path_to_routes,
                    DevSourceKind::Script => &mut map.script_path_to_routes,
                };
                by_path
                    .entry(normalize_path(path))
                    .or_default()
                    .insert(route_id.clone());
            }
        }
        map
    }

    /// Returns `true` when `path` is a tracked template source.
    pub(crate) fn contains_path(&self, path: &Path) -> bool {
        self.template_path_to_routes
            .contains_key(&normalize_path(path))
    }

    /// Route ids that declare `path` as a template source; empty when the path
    /// is not tracked.
    pub(crate) fn routes_for(&self, path: &Path) -> HashSet<String> {
        self.template_path_to_routes
            .get(&normalize_path(path))
            .cloned()
            .unwrap_or_default()
    }

    /// Returns `true` when `path` is a tracked script source.
    pub(crate) fn contains_script_path(&self, path: &Path) -> bool {
        self.script_path_to_routes
            .contains_key(&normalize_path(path))
    }

    /// Route ids that declare `path` as a script source; empty when the path is
    /// not tracked.
    pub(crate) fn script_routes_for(&self, path: &Path) -> HashSet<String> {
        self.script_path_to_routes
            .get(&normalize_path(path))
            .cloned()
            .unwrap_or_default()
    }

    /// Returns `true` when `route_id` still declares at least one tracked
    /// template source.
    pub(crate) fn has_targets_for(&self, route_id: &str) -> bool {
        self.template_path_to_routes
            .values()
            .any(|routes| routes.contains(route_id))
    }

    /// Every route id that still declares at least one tracked template
    /// source, in deterministic sorted order.
    ///
    /// Template/proto target routes only; script sources are excluded,
    /// matching [`Self::has_targets_for`].
    pub(crate) fn target_route_ids(&self) -> BTreeSet<String> {
        self.template_path_to_routes
            .values()
            .flat_map(|routes| routes.iter().cloned())
            .collect()
    }

    /// Unique parent directories of every tracked source, template or script.
    ///
    /// Directories already subscribed as route roots are NOT removed here;
    /// that subtraction belongs to the watcher wrapper.
    pub(crate) fn parent_dirs(&self) -> Vec<PathBuf> {
        self.template_path_to_routes
            .keys()
            .chain(self.script_path_to_routes.keys())
            .filter_map(|path| path.parent().map(Path::to_path_buf))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect()
    }

    /// Returns `true` when no sources of either kind are tracked.
    pub(crate) fn is_empty(&self) -> bool {
        self.template_path_to_routes.is_empty() && self.script_path_to_routes.is_empty()
    }
}

/// Normalize a path to an absolute, canonical path when possible.
///
/// Relative paths are first joined onto the current directory. Existing
/// paths are canonicalized so watcher events and registered sources compare
/// equal across symlinked roots (notably macOS `/var` vs `/private/var`,
/// where `tempfile` and notify disagree). For paths that no longer exist,
/// including notify `Remove` events, canonicalization fails; in that case
/// `.`/`..` are resolved textually as a deterministic fallback. Task 2.2
/// must pass `watch_dirs` through the same normalization (here) rather than
/// mixing raw and canonical roots.
#[cfg_attr(not(test), allow(dead_code))] // consumed by the extracted loop (Task 2.2)
fn normalize_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    };

    if let Ok(canonical) = std::fs::canonicalize(&absolute) {
        return canonical;
    }

    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Returns `true` for create/modify/remove event kinds.
fn is_reload_kind(event: &Event) -> bool {
    matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    )
}

/// Returns `true` when `path` is a YAML/JSON file under one of `route_roots`.
fn is_route_file_path(path: &Path, route_roots: &[PathBuf]) -> bool {
    let is_route_extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| matches!(ext, "yaml" | "yml" | "json"))
        .unwrap_or(false);
    if !is_route_extension {
        return false;
    }

    let normalized = normalize_path(path);
    route_roots
        .iter()
        .any(|root| normalized.starts_with(normalize_path(root)))
}

/// Classify a notify event against the dev-target map and route roots.
///
/// Dev-target paths take precedence over the route-file extension check, so a
/// tracked `.yaml` template source is treated as a dev target. A tracked
/// script source yields [`EventClass::ScriptSource`]; scripts are checked after
/// templates because a path cannot be both kinds of target for the same route,
/// and before the route-file extension check because a script source may itself
/// be a `.yaml`/`.yml`/`.json` file under a route root.
/// Events in asset-only directories (outside every route root) return `None`
/// and must be ignored.
#[cfg_attr(not(test), allow(dead_code))]
fn classify_event(
    event: &Event,
    dev_map: &DevTargetMap,
    route_roots: &[PathBuf],
) -> Option<EventClass> {
    if !is_reload_kind(event) {
        return None;
    }

    if event.paths.iter().any(|path| dev_map.contains_path(path)) {
        return Some(EventClass::DevTarget);
    }

    if event
        .paths
        .iter()
        .any(|path| dev_map.contains_script_path(path))
    {
        return Some(EventClass::ScriptSource);
    }

    if event
        .paths
        .iter()
        .any(|path| is_route_file_path(path, route_roots))
    {
        return Some(EventClass::RouteFile);
    }

    None
}

/// Deliver one watcher event to the reload channel without blocking.
///
/// Three lanes:
/// * A rescan notice (`need_rescan()`, e.g. notify's kernel queue-overflow
///   mapping) arms the shared pending-rescan flag and stores a wake; it is
///   never queued.
/// * A kind-rejected event (any kind outside create, modify and remove) is
///   dropped at the source: it is never queued and never arms the flag.
/// * Create/modify/remove events and watcher errors are queued without
///   blocking. When the bounded channel is full (or closed), the drop is
///   coalesced into the shared pending-rescan flag plus a stored wake so the
///   consumer observes it even after draining and parking.
fn forward_watch_event(
    tx: &mpsc::Sender<notify::Result<Event>>,
    res: notify::Result<Event>,
    overflow_flag: &AtomicBool,
    overflow_wake: &Notify,
) {
    match res {
        Ok(event) => {
            if event.need_rescan() {
                overflow_flag.store(true, Ordering::Release);
                overflow_wake.notify_one();
                return;
            }
            if !is_reload_kind(&event) {
                return;
            }
            if tx.try_send(Ok(event)).is_err() {
                overflow_flag.store(true, Ordering::Release);
                overflow_wake.notify_one();
            }
        }
        Err(err) => {
            if tx.try_send(Err(err)).is_err() {
                overflow_flag.store(true, Ordering::Release);
                overflow_wake.notify_one();
            }
        }
    }
}

/// Extract unique existing parent directories from glob patterns.
///
/// Given patterns like `"routes/*.yaml"` or `"/abs/**/*.yaml"`, walks up
/// from each path until the first non-glob segment and collects the
/// resulting existing directories.
pub fn resolve_watch_dirs(patterns: &[String]) -> Vec<PathBuf> {
    let mut dirs: HashSet<PathBuf> = HashSet::new();

    for pattern in patterns {
        let path = Path::new(pattern.as_str());

        let dir = if path.is_dir() {
            path.to_path_buf()
        } else {
            // Walk toward root until no glob characters remain.
            let mut candidate = path;
            loop {
                let s = candidate.to_string_lossy();
                if s.contains('*') || s.contains('?') || s.contains('[') {
                    match candidate.parent() {
                        Some(p) => candidate = p,
                        None => break,
                    }
                } else {
                    break;
                }
            }
            candidate.to_path_buf()
        };

        if dir.as_os_str().is_empty() {
            // Relative pattern with no parent — watch current dir
            dirs.insert(PathBuf::from("."));
        } else if dir.exists() {
            dirs.insert(dir);
        }
    }

    dirs.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use async_trait::async_trait;
    use camel_component_api::template_reload::{
        TemplateReloadRegistry, TemplateReloadStaged, TemplateReloadTarget,
    };
    use futures::future::BoxFuture;
    use notify::{
        Event, EventHandler, EventKind, RecommendedWatcher, RecursiveMode, Watcher, WatcherKind,
    };
    use tokio::sync::{Notify, mpsc, watch};
    use tokio_util::sync::CancellationToken;

    use crate::CamelContext;
    use crate::context::RuntimeExecutionHandle;
    use crate::hot_reload::application::execute_reload_actions;
    use crate::hot_reload::domain::ReloadAction;
    use crate::lifecycle::application::route_definition::RouteDefinition;
    use camel_api::CamelError;

    use super::{
        DevSourceKind, DevTargetMap, EventClass, PassOutcome, ReloadWatcher, bounded_dispatch,
        classify_event, derive_rebuilt_route_ids, derive_removed_route_ids, forward_watch_event,
        is_reload_kind, is_route_file_path, normalize_path, publish_parents, reload_dispatch_bound,
        resolve_watch_dirs, run_reload_loop, watch_and_reload, watch_and_reload_with_barriers,
        watch_and_reload_with_barriers_and_factory,
    };

    type ReloadPass =
        Box<dyn Fn() -> BoxFuture<'static, Result<PassOutcome, CamelError>> + Send + Sync>;
    type DispatchReload =
        Box<dyn Fn(&str) -> BoxFuture<'static, Result<(), CamelError>> + Send + Sync>;

    /// Concrete staged marker for the test target.
    struct FakeStaged;

    impl TemplateReloadStaged for FakeStaged {
        fn into_any(self: Box<Self>) -> Box<dyn Any> {
            self
        }
    }

    type CommitWitness = (Arc<AtomicU64>, Mutex<watch::Receiver<(u64, u64)>>);

    /// Test reload target with a committed source list that may grow on commit.
    ///
    /// `watch_sources` reports only the committed list. A commit installs the
    /// pending list, mirroring real targets that re-resolve their dependency
    /// closure and report the new one afterwards.
    struct FakeReloadTarget {
        route: String,
        sources: Mutex<Vec<PathBuf>>,
        pending: Mutex<Vec<PathBuf>>,
        generation: AtomicU64,
        commits: Arc<AtomicUsize>,
        tracked_path: Mutex<PathBuf>,
        commit_payloads: Mutex<Vec<Vec<u8>>>,
        commit_witness: Mutex<Option<CommitWitness>>,
    }

    impl FakeReloadTarget {
        fn new(route: &str, sources: Vec<PathBuf>) -> Arc<Self> {
            Arc::new(Self {
                route: route.to_string(),
                sources: Mutex::new(sources.clone()),
                pending: Mutex::new(sources),
                generation: AtomicU64::new(0),
                commits: Arc::new(AtomicUsize::new(0)),
                tracked_path: Mutex::new(PathBuf::new()),
                commit_payloads: Mutex::new(Vec::new()),
                commit_witness: Mutex::new(None),
            })
        }

        fn set_tracked_path(&self, path: PathBuf) {
            *self.tracked_path.lock().expect("tracked path poisoned") = path;
        }

        fn set_commit_witness(&self, cell: Arc<AtomicU64>, rx: watch::Receiver<(u64, u64)>) {
            *self.commit_witness.lock().expect("commit witness poisoned") =
                Some((cell, Mutex::new(rx)));
        }

        fn as_dyn(self: &Arc<Self>) -> Arc<dyn TemplateReloadTarget> {
            let concrete: Arc<Self> = Arc::clone(self);
            concrete
        }

        /// Install the pending list without a commit (simulates a route pass
        /// re-deriving from a freshly committed closure).
        fn install_pending(&self) {
            let pending = self.pending.lock().expect("pending poisoned").clone();
            *self.sources.lock().expect("sources poisoned") = pending;
            self.generation.fetch_add(1, Ordering::SeqCst);
        }

        fn set_pending(&self, sources: Vec<PathBuf>) {
            *self.pending.lock().expect("pending poisoned") = sources;
        }
    }

    #[async_trait]
    impl TemplateReloadTarget for FakeReloadTarget {
        fn route_id(&self) -> &str {
            &self.route
        }
        fn reload_timeout(&self) -> Duration {
            Duration::from_secs(5)
        }
        fn current_generation(&self) -> u64 {
            self.generation.load(Ordering::SeqCst)
        }
        async fn build(&self) -> Result<(Box<dyn TemplateReloadStaged>, u64), CamelError> {
            Ok((Box::new(FakeStaged), self.generation.load(Ordering::SeqCst)))
        }
        fn commit(&self, _staged: Box<dyn TemplateReloadStaged>) {
            let pending = self.pending.lock().expect("pending poisoned").clone();
            *self.sources.lock().expect("sources poisoned") = pending;
            self.generation.fetch_add(1, Ordering::SeqCst);
            if let Some(witness) = self
                .commit_witness
                .lock()
                .expect("commit witness poisoned")
                .as_ref()
            {
                let seq = witness
                    .1
                    .lock()
                    .expect("commit witness poisoned")
                    .borrow()
                    .0;
                witness.0.store(seq, Ordering::SeqCst);
            }
            let tracked = self
                .tracked_path
                .lock()
                .expect("tracked path poisoned")
                .clone();
            let payload = if tracked.as_os_str().is_empty() {
                Vec::new()
            } else {
                fs::read(&tracked).unwrap_or_default()
            };
            self.commit_payloads
                .lock()
                .expect("commit payload log poisoned")
                .push(payload);
            self.commits.fetch_add(1, Ordering::SeqCst);
        }
        fn watch_sources(&self) -> Vec<PathBuf> {
            self.sources.lock().expect("sources poisoned").clone()
        }
    }

    /// Shared state between a `SaturationWatcher` and the test that owns it.
    #[derive(Clone)]
    struct SaturationState {
        handler_slot: Arc<Mutex<Option<Box<dyn EventHandler>>>>,
        watch_calls: Arc<AtomicUsize>,
        cancel_hook: Arc<Mutex<Option<CancellationToken>>>,
    }

    impl SaturationState {
        fn new() -> Self {
            Self {
                handler_slot: Arc::new(Mutex::new(None)),
                watch_calls: Arc::new(AtomicUsize::new(0)),
                cancel_hook: Arc::new(Mutex::new(None)),
            }
        }
    }

    /// Test watcher with no filesystem backend: `watch()` saturates the
    /// production event channel synchronously through the captured callback.
    struct SaturationWatcher {
        handler_slot: Arc<Mutex<Option<Box<dyn EventHandler>>>>,
        watch_calls: Arc<AtomicUsize>,
        cancel_hook: Arc<Mutex<Option<CancellationToken>>>,
    }

    impl SaturationWatcher {
        fn with_state(handler: Box<dyn EventHandler>, state: SaturationState) -> Self {
            *state.handler_slot.lock().expect("handler slot poisoned") = Some(handler);
            Self {
                handler_slot: state.handler_slot,
                watch_calls: state.watch_calls,
                cancel_hook: state.cancel_hook,
            }
        }
    }

    impl Watcher for SaturationWatcher {
        fn new<F: EventHandler>(event_handler: F, _config: notify::Config) -> notify::Result<Self> {
            Ok(Self::with_state(
                Box::new(event_handler),
                SaturationState::new(),
            ))
        }

        fn watch(&mut self, path: &Path, _recursive_mode: RecursiveMode) -> notify::Result<()> {
            let call = self.watch_calls.fetch_add(1, Ordering::SeqCst) + 1;
            {
                let mut slot = self.handler_slot.lock().expect("handler slot poisoned");
                let handler = slot.as_mut().expect("watcher handler captured");
                for i in 0..70 {
                    let event_path = format!("{}/f{}.txt", path.display(), i);
                    handler.handle_event(Ok(make_event(
                        &[event_path.as_str()],
                        EventKind::Create(notify::event::CreateKind::Any),
                    )));
                }
            }
            if call >= 2
                && let Some(token) = self
                    .cancel_hook
                    .lock()
                    .expect("cancel hook poisoned")
                    .clone()
            {
                token.cancel();
            }
            Ok(())
        }

        fn unwatch(&mut self, _path: &Path) -> notify::Result<()> {
            Ok(())
        }

        fn configure(&mut self, _option: notify::Config) -> notify::Result<bool> {
            Ok(false)
        }

        fn kind() -> WatcherKind {
            WatcherKind::PollWatcher
        }
    }

    fn e2e_route_id() -> String {
        format!(
            "watch-deadlock-e2e-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before unix epoch")
                .as_nanos()
        )
    }

    struct SaturationWatcherHandle {
        ready_rx: watch::Receiver<bool>,
        completion_rx: std::sync::mpsc::Receiver<Result<(), CamelError>>,
        join: std::thread::JoinHandle<()>,
    }

    /// Run the barrier watcher with the fake saturation watcher on a dedicated
    /// thread and current-thread runtime. The provider filters the global
    /// registry to `route_id` so parallel fixtures never cross-dispatch.
    fn spawn_saturation_watcher(
        controller: RuntimeExecutionHandle,
        watch_dirs: Vec<PathBuf>,
        route_id: String,
        state: SaturationState,
        shutdown: CancellationToken,
    ) -> SaturationWatcherHandle {
        let provider_route = route_id.clone();
        let dev_provider = move || {
            template_kind_sources(
                TemplateReloadRegistry::global()
                    .route_watch_sources()
                    .into_iter()
                    .filter(|(route, _)| route.as_str() == provider_route.as_str())
                    .collect::<Vec<(String, Vec<PathBuf>)>>(),
            )
        };
        let (ready_tx, ready_rx) = watch::channel(false);
        let (version_tx, version_rx) = watch::channel(0u64);
        let (completion_tx, completion_rx) = std::sync::mpsc::channel();
        let join = std::thread::spawn(move || {
            let _version_rx = version_rx;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build current-thread runtime");
            let result = runtime.block_on(watch_and_reload_with_barriers_and_factory(
                watch_dirs,
                controller,
                || Ok(vec![]),
                dev_provider,
                noop_publish,
                Some(shutdown),
                Duration::from_millis(50),
                Duration::from_millis(20),
                ready_tx,
                version_tx,
                move |handler| {
                    let watcher = SaturationWatcher::with_state(Box::new(handler), state.clone());
                    Ok(Box::new(watcher) as Box<dyn Watcher + Send>)
                },
                None,
            ));
            completion_tx
                .send(result)
                .expect("completion receiver dropped");
        });
        SaturationWatcherHandle {
            ready_rx,
            completion_rx,
            join,
        }
    }

    /// Yield-spin until `cond` holds or `bound` elapses. No sleeps (lint).
    async fn wait_for_condition<F>(mut cond: F, bound: Duration)
    where
        F: FnMut() -> bool,
    {
        let start = std::time::Instant::now();
        loop {
            if cond() {
                return;
            }
            assert!(
                std::time::Instant::now() < start + bound,
                "condition not met within {bound:?}"
            );
            let _ = tokio::time::timeout(Duration::from_millis(1), tokio::task::yield_now()).await;
        }
    }

    /// Yield-spin until `cond` holds or `bound` elapses; the panic names `phase` so CI output locates the failing gate.
    async fn wait_for_condition_named<F>(phase: &'static str, mut cond: F, bound: Duration)
    where
        F: FnMut() -> bool,
    {
        let start = std::time::Instant::now();
        loop {
            if cond() {
                return;
            }
            assert!(
                std::time::Instant::now() < start + bound,
                "[{phase}] condition not met within {bound:?}"
            );
            let _ = tokio::time::timeout(Duration::from_millis(1), tokio::task::yield_now()).await;
        }
    }

    async fn await_ready(mut ready_rx: watch::Receiver<bool>) {
        let ready = tokio::time::timeout(Duration::from_secs(2), ready_rx.wait_for(|v| *v))
            .await
            .expect("watcher-ready barrier did not fire");
        assert!(ready.is_ok(), "watcher-ready sender dropped");
    }

    async fn await_version_after(version_rx: &mut watch::Receiver<u64>, base: u64) {
        let bumped = tokio::time::timeout(
            Duration::from_secs(2),
            version_rx.wait_for(|version| *version > base),
        )
        .await
        .expect("reconciliation version bump did not arrive");
        assert!(bumped.is_ok(), "reconciliation sender dropped");
    }

    #[allow(clippy::type_complexity)]
    fn spawn_watcher<F>(
        controller: RuntimeExecutionHandle,
        watch_dirs: Vec<PathBuf>,
        route_id: String,
        discover_fn: F,
    ) -> (
        CancellationToken,
        watch::Receiver<bool>,
        watch::Receiver<u64>,
        tokio::task::JoinHandle<Result<(), CamelError>>,
    )
    where
        F: Fn() -> Result<Vec<RouteDefinition>, CamelError> + Send + Sync + 'static,
    {
        let (ready_tx, ready_rx) = watch::channel(false);
        let (version_tx, version_rx) = watch::channel(0u64);
        let shutdown = CancellationToken::new();
        let provider = move || {
            template_kind_sources(
                TemplateReloadRegistry::global()
                    .route_watch_sources()
                    .into_iter()
                    .filter(|(route, _)| route.as_str() == route_id.as_str())
                    .collect::<Vec<(String, Vec<PathBuf>)>>(),
            )
        };
        let handle = tokio::spawn(watch_and_reload_with_barriers(
            watch_dirs,
            controller,
            discover_fn,
            provider,
            noop_publish,
            Some(shutdown.clone()),
            Duration::from_millis(50),
            Duration::from_millis(20),
            ready_tx,
            version_tx,
        ));
        (shutdown, ready_rx, version_rx, handle)
    }

    async fn stop_watcher(
        shutdown: CancellationToken,
        handle: tokio::task::JoinHandle<Result<(), CamelError>>,
    ) {
        shutdown.cancel();
        let result = tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("watcher did not stop")
            .expect("watcher task panicked");
        assert!(result.is_ok(), "watcher returned an error: {result:?}");
    }

    fn fresh_registry() -> &'static TemplateReloadRegistry {
        Box::leak(Box::new(TemplateReloadRegistry::default()))
    }

    /// Sets a flag when dropped, proving a parked dispatch future was dropped.
    struct DropFlag(Arc<AtomicBool>);

    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    fn modify_event(path: &str) -> Event {
        make_event(&[path], modify_content())
    }

    /// Let the spawned-side loop future run to its next await point under a
    /// paused clock. `yield_now` is a finite scheduler yield, not a sleep.
    async fn settle() {
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    fn reload_pass_counter(calls: Arc<AtomicUsize>, rebuilt: Vec<String>) -> ReloadPass {
        Box::new(move || {
            let calls = Arc::clone(&calls);
            let rebuilt = rebuilt.clone();
            Box::pin(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(PassOutcome {
                    rebuilt,
                    removed: Vec::new(),
                    aborted: false,
                })
            })
        })
    }

    /// Publish hook that ignores every outcome. Integration scenarios that do
    /// not exercise script sources pass this.
    fn noop_publish(_rebuilt: &[String], _removed: &[String]) {}

    /// Recorded `(rebuilt, removed)` pairs from a publish hook.
    type PublishLog = Arc<Mutex<Vec<(Vec<String>, Vec<String>)>>>;
    /// Publish hook accepting one pass outcome.
    type PublishHook = Box<dyn Fn(&[String], &[String]) + Send + Sync>;

    /// Publish hook that records every `(rebuilt, removed)` pair it receives.
    fn publish_logger(calls: PublishLog) -> PublishHook {
        Box::new(move |rebuilt: &[String], removed: &[String]| {
            calls
                .lock()
                .expect("publish log poisoned")
                .push((rebuilt.to_vec(), removed.to_vec()));
        })
    }

    /// Install a bare registry as the process-global tracing default, once per
    /// test binary. Guards the `capture_logs` tests against callsite-interest
    /// poisoning: `tracing` caches each callsite's `Interest` process-wide
    /// from its FIRST macro execution, evaluated against the executing
    /// thread's dispatcher. Subscriber-less sibling tests can cache
    /// `Interest::never` first, so a later thread-local `with_default`
    /// capture silently drops events. The global registry heals prior poison
    /// and floors future interest evaluations at `sometimes` (the
    /// `route_controller_trait_tests` pattern; bd rc-img5).
    fn ensure_global_tracing_default() {
        static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        if INIT.set(()).is_ok() {
            let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
        }
    }

    /// Capture layer recording `(level, message)` pairs for WARN/DEBUG events.
    struct BackoffCaptureLayer {
        events: Arc<Mutex<Vec<(tracing::Level, String)>>>,
    }

    struct MessageVisitor<'a> {
        message: &'a mut String,
    }

    impl tracing::field::Visit for MessageVisitor<'_> {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                *self.message = format!("{value:?}");
            }
        }
    }

    impl<S> tracing_subscriber::Layer<S> for BackoffCaptureLayer
    where
        S: tracing::Subscriber,
    {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let level = *event.metadata().level();
            if level != tracing::Level::WARN && level != tracing::Level::DEBUG {
                return;
            }
            let mut message = String::new();
            event.record(&mut MessageVisitor {
                message: &mut message,
            });
            self.events
                .lock()
                .expect("tracing capture poisoned")
                .push((level, message));
        }
    }

    fn backoff_recovery_messages(
        events: &[(tracing::Level, String)],
        level: tracing::Level,
    ) -> Vec<String> {
        events
            .iter()
            .filter(|(event_level, message)| {
                *event_level == level && message.contains("overflow recovery deferred")
            })
            .map(|(_, message)| message.clone())
            .collect()
    }

    /// Dispatch bound the loop tests exercise: the production bound helper
    /// applied to the injected route id (registry deadline plus drain), so the
    /// loggers below run through `bounded_dispatch` under the same bound the
    /// watcher uses instead of an unbounded test-local future.
    fn test_dispatch_bound(route_id: &str) -> Duration {
        reload_dispatch_bound(route_id, Duration::ZERO)
    }

    fn dispatch_logger(
        calls: Arc<Mutex<Vec<String>>>,
        shutdown: CancellationToken,
    ) -> DispatchReload {
        Box::new(move |route_id: &str| {
            let calls = Arc::clone(&calls);
            let route_id = route_id.to_string();
            let shutdown = shutdown.clone();
            Box::pin(async move {
                let bound = test_dispatch_bound(&route_id);
                bounded_dispatch(
                    async move {
                        calls.lock().expect("dispatch log poisoned").push(route_id);
                        Ok(())
                    },
                    bound,
                    Some(&shutdown),
                )
                .await
            })
        })
    }

    type InstantDispatchLog = Arc<Mutex<Vec<(String, tokio::time::Instant)>>>;

    fn instant_dispatch_logger(
        calls: InstantDispatchLog,
        shutdown: CancellationToken,
    ) -> DispatchReload {
        Box::new(move |route_id: &str| {
            let calls = Arc::clone(&calls);
            let route_id = route_id.to_string();
            let shutdown = shutdown.clone();
            Box::pin(async move {
                let bound = test_dispatch_bound(&route_id);
                bounded_dispatch(
                    async move {
                        let instant = tokio::time::Instant::now();
                        calls
                            .lock()
                            .expect("dispatch log poisoned")
                            .push((route_id, instant));
                        Ok(())
                    },
                    bound,
                    Some(&shutdown),
                )
                .await
            })
        })
    }

    fn make_event(paths: &[&str], kind: EventKind) -> Event {
        Event {
            kind,
            paths: paths.iter().map(PathBuf::from).collect(),
            attrs: Default::default(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn normalize_path_resolves_symlinked_existing_paths() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().expect("temp dir");
        let real = tmp.path().join("real");
        let link = tmp.path().join("link");
        fs::create_dir(&real).expect("create real dir");
        symlink(&real, &link).expect("create symlink");

        assert_eq!(normalize_path(&link), normalize_path(&real));
    }

    #[test]
    fn resolve_watch_dirs_returns_existing_dir_pattern_and_ignores_missing() {
        let root = std::env::temp_dir().join(format!(
            "camel-reload-watch-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before unix epoch")
                .as_nanos()
        ));
        let existing = root.join("routes");
        fs::create_dir_all(&existing).expect("create temp dir");

        let patterns = vec![
            existing.to_string_lossy().to_string(),
            root.join("missing").to_string_lossy().to_string(),
        ];

        let dirs = resolve_watch_dirs(&patterns);

        assert!(dirs.contains(&existing));
        assert_eq!(dirs.len(), 1);

        fs::remove_dir_all(&root).expect("cleanup temp dir");
    }

    #[test]
    fn resolve_watch_dirs_walks_up_glob_segments() {
        let root = std::env::temp_dir().join(format!(
            "camel-reload-watch-glob-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before unix epoch")
                .as_nanos()
        ));
        let nested = root.join("a").join("b");
        fs::create_dir_all(&nested).expect("create nested temp dir");

        let pattern = nested
            .join("**")
            .join("*.yaml")
            .to_string_lossy()
            .to_string();

        let dirs = resolve_watch_dirs(&[pattern]);

        assert!(dirs.contains(&nested));

        fs::remove_dir_all(&root).expect("cleanup temp dir");
    }

    #[test]
    fn resolve_watch_dirs_uses_current_dir_for_relative_no_parent_pattern() {
        let dirs = resolve_watch_dirs(&["*.yaml".to_string()]);
        assert_eq!(dirs, vec![PathBuf::from(".")]);
    }

    #[tokio::test]
    async fn watch_and_reload_returns_immediately_when_shutdown_is_cancelled() {
        let token = CancellationToken::new();
        token.cancel();

        let ctx = CamelContext::builder().build().await.unwrap();
        let result = watch_and_reload(
            vec![],
            ctx.runtime_execution_handle(),
            || Ok(vec![]),
            Vec::<(String, Vec<(PathBuf, DevSourceKind)>)>::new,
            noop_publish,
            Some(token),
            Duration::from_millis(1),
            Duration::from_millis(1),
        )
        .await;

        assert!(result.is_ok());
    }

    #[test]
    fn is_route_file_path_rejects_non_reload_extension() {
        let roots = vec![PathBuf::from("routes")];
        let ev = make_event(
            &["routes/test.toml"],
            EventKind::Create(notify::event::CreateKind::File),
        );
        assert!(!is_route_file_path(&ev.paths[0], &roots));
    }

    #[test]
    fn is_route_file_path_rejects_editor_swap_file() {
        let roots = vec![PathBuf::from("routes")];
        let ev = make_event(
            &["routes/route.yaml.swp"],
            EventKind::Create(notify::event::CreateKind::File),
        );
        assert!(!is_route_file_path(&ev.paths[0], &roots));
    }

    #[test]
    fn is_route_file_path_rejects_path_without_extension() {
        let roots = vec![PathBuf::from("routes")];
        let ev = make_event(
            &["routes/Makefile"],
            EventKind::Create(notify::event::CreateKind::File),
        );
        assert!(!is_route_file_path(&ev.paths[0], &roots));
    }

    #[test]
    fn is_route_file_path_accepts_yml_and_json_under_route_root() {
        let roots = vec![PathBuf::from("routes")];
        for path in ["routes/route.yml", "routes/route.json"] {
            let ev = make_event(&[path], EventKind::Create(notify::event::CreateKind::File));
            assert!(
                is_route_file_path(&ev.paths[0], &roots),
                "{path} should be a route file"
            );
        }
    }

    #[test]
    fn resolve_watch_dirs_deduplicates_same_directory() {
        let root = std::env::temp_dir().join(format!(
            "camel-reload-watch-dedup-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before unix epoch")
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create temp dir");

        let patterns = vec![
            root.join("*.yaml").to_string_lossy().to_string(),
            root.join("*.yml").to_string_lossy().to_string(),
        ];

        let dirs = resolve_watch_dirs(&patterns);
        assert_eq!(dirs.len(), 1);
        assert!(dirs.contains(&root));

        fs::remove_dir_all(&root).expect("cleanup temp dir");
    }

    #[test]
    fn resolve_watch_dirs_handles_absolute_glob_pattern() {
        let root = std::env::temp_dir().join(format!(
            "camel-reload-watch-abs-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before unix epoch")
                .as_nanos()
        ));
        let nested = root.join("routes").join("sub");
        fs::create_dir_all(&nested).expect("create nested temp dir");

        let pattern = root
            .join("routes")
            .join("**")
            .join("*.yaml")
            .to_string_lossy()
            .to_string();

        let dirs = resolve_watch_dirs(&[pattern]);
        assert!(dirs.iter().any(|d| d.starts_with(root.join("routes"))));

        fs::remove_dir_all(&root).expect("cleanup temp dir");
    }

    #[test]
    fn resolve_watch_dirs_empty_patterns_returns_empty() {
        let dirs = resolve_watch_dirs(&[]);
        assert!(dirs.is_empty());
    }

    #[test]
    fn resolve_watch_dirs_ignores_nonexistent_parent_of_glob() {
        let dirs = resolve_watch_dirs(&["/nonexistent/path/**/*.yaml".to_string()]);
        assert!(dirs.is_empty());
    }

    #[test]
    fn reload_watcher_struct_is_unit() {
        let _ = ReloadWatcher;
    }

    fn make_dev_map(sources: &[(&str, &[&str])]) -> DevTargetMap {
        let owned: Vec<(String, Vec<(PathBuf, DevSourceKind)>)> = sources
            .iter()
            .map(|(route, paths)| {
                (
                    (*route).to_string(),
                    paths
                        .iter()
                        .map(|path| (PathBuf::from(path), DevSourceKind::Template))
                        .collect(),
                )
            })
            .collect();
        DevTargetMap::from_sources(&owned)
    }

    /// Build a dev map from `(route, path, kind)` triples.
    fn make_kinded_dev_map(sources: &[(&str, &str, DevSourceKind)]) -> DevTargetMap {
        let owned: Vec<(String, Vec<(PathBuf, DevSourceKind)>)> = sources
            .iter()
            .map(|(route, path, kind)| ((*route).to_string(), vec![(PathBuf::from(path), *kind)]))
            .collect();
        DevTargetMap::from_sources(&owned)
    }

    /// Wrap a plain template watch snapshot as kind-tagged sources.
    fn template_kind_sources(
        sources: Vec<(String, Vec<PathBuf>)>,
    ) -> Vec<(String, Vec<(PathBuf, DevSourceKind)>)> {
        sources
            .into_iter()
            .map(|(route, paths)| {
                (
                    route,
                    paths
                        .into_iter()
                        .map(|path| (path, DevSourceKind::Template))
                        .collect(),
                )
            })
            .collect()
    }

    fn modify_content() -> EventKind {
        EventKind::Modify(notify::event::ModifyKind::Data(
            notify::event::DataChange::Content,
        ))
    }

    #[test]
    fn is_reload_kind_accepts_mutations_and_rejects_access() {
        assert!(is_reload_kind(&make_event(
            &["routes/route.yaml"],
            EventKind::Remove(notify::event::RemoveKind::File),
        )));
        assert!(is_reload_kind(&make_event(
            &["routes/route.yaml"],
            modify_content(),
        )));
        assert!(is_reload_kind(&make_event(
            &["routes/route.yaml"],
            EventKind::Create(notify::event::CreateKind::File),
        )));
        assert!(!is_reload_kind(&make_event(
            &["routes/route.yaml"],
            EventKind::Access(notify::event::AccessKind::Read),
        )));
    }

    #[test]
    fn classify_dev_target_path_takes_precedence_over_extension() {
        let dev_map = make_dev_map(&[("t1", &["routes/defs.yaml"])]);
        let ev = make_event(&["routes/defs.yaml"], modify_content());
        let roots = vec![PathBuf::from("routes")];

        assert_eq!(
            classify_event(&ev, &dev_map, &roots),
            Some(EventClass::DevTarget)
        );
    }

    #[test]
    fn classify_route_file_when_not_tracked() {
        let dev_map = DevTargetMap::default();
        let ev = make_event(
            &["routes/other.yaml"],
            EventKind::Create(notify::event::CreateKind::File),
        );
        let roots = vec![PathBuf::from("routes")];

        assert_eq!(
            classify_event(&ev, &dev_map, &roots),
            Some(EventClass::RouteFile)
        );
    }

    #[test]
    fn unrelated_yaml_outside_route_roots_is_ignored() {
        let dev_map = DevTargetMap::default();
        let ev = make_event(
            &["assets/data.yaml"],
            EventKind::Create(notify::event::CreateKind::File),
        );
        let roots = vec![PathBuf::from("routes")];

        let class = classify_event(&ev, &dev_map, &roots);
        assert_ne!(class, Some(EventClass::RouteFile));
        assert_ne!(class, Some(EventClass::DevTarget));
        assert_eq!(class, None);
    }

    #[test]
    fn dev_map_limited_to_declared_sources() {
        let a = PathBuf::from("/work/site/a.jinja");
        let b = PathBuf::from("/work/site/b.jinja");
        let c = PathBuf::from("/work/site/part/c.jinja");
        let schema = PathBuf::from("/work/proto/schema.proto");
        let import = PathBuf::from("/work/proto/import.proto");
        let undeclared = PathBuf::from("/work/proto/never_declared.proto");

        let sources = vec![
            (
                "t1".to_string(),
                vec![
                    (a.clone(), DevSourceKind::Template),
                    (b.clone(), DevSourceKind::Template),
                    (c.clone(), DevSourceKind::Template),
                ],
            ),
            (
                "v1".to_string(),
                vec![
                    (schema.clone(), DevSourceKind::Template),
                    (import.clone(), DevSourceKind::Template),
                ],
            ),
        ];
        let map = DevTargetMap::from_sources(&sources);

        assert!(DevTargetMap::default().is_empty());
        assert!(!map.is_empty());
        for path in [&a, &b, &c, &schema, &import] {
            assert!(map.contains_path(path), "expected tracked path {path:?}");
        }
        assert!(!map.contains_path(&undeclared));

        let routes = map.routes_for(&schema);
        assert_eq!(routes.len(), 1);
        assert!(routes.contains("v1"));
    }

    #[test]
    fn dev_map_parent_dirs_unique() {
        let sources = vec![
            (
                "t1".to_string(),
                vec![
                    (
                        PathBuf::from("/work/site/page.jinja"),
                        DevSourceKind::Template,
                    ),
                    (
                        PathBuf::from("/work/site/other.jinja"),
                        DevSourceKind::Template,
                    ),
                ],
            ),
            (
                "v1".to_string(),
                vec![(
                    PathBuf::from("/work/proto/schema.proto"),
                    DevSourceKind::Template,
                )],
            ),
        ];

        let dirs = DevTargetMap::from_sources(&sources).parent_dirs();

        assert_eq!(dirs.len(), 2, "expected unique parent dirs, got {dirs:?}");
        assert!(dirs.contains(&PathBuf::from("/work/site")));
        assert!(dirs.contains(&PathBuf::from("/work/proto")));
    }

    // ── run_reload_loop (synthetic event source) ────────────────────────────

    #[tokio::test(start_paused = true)]
    async fn dev_target_event_dispatches_per_route() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");

        let debounce = Duration::from_millis(50);
        let dev_map = make_dev_map(&[("t1", &["templates/page.jinja"])]);
        let provider = move || dev_map.clone();
        let reload_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&reload_calls), Vec::new());
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let token = CancellationToken::new();
        let dispatch = dispatch_logger(Arc::clone(&dispatched), token.clone());

        let (tx, rx) = mpsc::channel(64);
        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Notify::new()),
            debounce,
            None,
        );

        let driver = async {
            tx.send(Ok(modify_event("templates/page.jinja")))
                .await
                .expect("send event");
            settle().await;
            tokio::time::advance(debounce).await;
            settle().await;
            token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok());
        assert_eq!(
            reload_calls.load(Ordering::SeqCst),
            0,
            "dev-target batch must not run the route pass"
        );
        assert_eq!(
            *dispatched.lock().expect("dispatch log poisoned"),
            vec!["t1".to_string()]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn debounce_coalesces_rapid_edits() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");

        let debounce = Duration::from_millis(50);
        let dev_map = make_dev_map(&[("t1", &["templates/page.jinja"])]);
        let provider = move || dev_map.clone();
        let reload_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&reload_calls), Vec::new());
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let token = CancellationToken::new();
        let dispatch = dispatch_logger(Arc::clone(&dispatched), token.clone());

        let (tx, rx) = mpsc::channel(64);
        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Notify::new()),
            debounce,
            None,
        );

        let driver = async {
            for _ in 0..3 {
                tx.send(Ok(modify_event("templates/page.jinja")))
                    .await
                    .expect("send event");
            }
            settle().await;
            tokio::time::advance(debounce).await;
            settle().await;
            token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok());
        assert_eq!(
            *dispatched.lock().expect("dispatch log poisoned"),
            vec!["t1".to_string()],
            "rapid edits within one debounce window must yield one dispatch"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn route_without_targets_skipped_and_loop_continues() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");

        let debounce = Duration::from_millis(50);
        let dev_map = make_dev_map(&[("t1", &["templates/page.jinja"])]);
        let provider = move || dev_map.clone();
        let reload_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&reload_calls), Vec::new());
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let token = CancellationToken::new();
        let dispatch = dispatch_logger(Arc::clone(&dispatched), token.clone());

        let (tx, rx) = mpsc::channel(64);
        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Notify::new()),
            debounce,
            None,
        );

        let driver = async {
            // Untracked, non-route file: classified as neither, so it must be
            // ignored without starting a debounce window or dispatching.
            tx.send(Ok(modify_event("assets/unrelated.jinja")))
                .await
                .expect("send unrelated event");
            settle().await;
            tx.send(Ok(modify_event("templates/page.jinja")))
                .await
                .expect("send tracked event");
            settle().await;
            tokio::time::advance(debounce).await;
            settle().await;
            token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok());
        assert_eq!(
            reload_calls.load(Ordering::SeqCst),
            0,
            "target-less events must not run the route pass"
        );
        assert_eq!(
            *dispatched.lock().expect("dispatch log poisoned"),
            vec!["t1".to_string()],
            "the loop must keep processing after an unmatched event"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn dispatch_timeout_drops_without_late_commit() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");

        let debounce = Duration::from_millis(50);
        let bound = Duration::from_millis(100);
        let dev_map = make_dev_map(&[("t1", &["templates/page.jinja"])]);
        let provider = move || dev_map.clone();
        let reload_pass = reload_pass_counter(Arc::new(AtomicUsize::new(0)), Vec::new());

        let token = CancellationToken::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicBool::new(false));
        let dispatch: DispatchReload = {
            let calls = Arc::clone(&calls);
            let dropped = Arc::clone(&dropped);
            let token = token.clone();
            Box::new(move |_route_id: &str| {
                let call_index = calls.fetch_add(1, Ordering::SeqCst);
                let dropped = Arc::clone(&dropped);
                let token = token.clone();
                Box::pin(async move {
                    if call_index == 0 {
                        let guard = DropFlag(dropped);
                        bounded_dispatch(
                            async move {
                                let _guard = guard;
                                futures::future::pending::<Result<(), CamelError>>().await
                            },
                            bound,
                            Some(&token),
                        )
                        .await
                    } else {
                        Ok(())
                    }
                }) as BoxFuture<'static, Result<(), CamelError>>
            })
        };

        let (tx, rx) = mpsc::channel(64);
        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Notify::new()),
            debounce,
            None,
        );

        let driver = async {
            tx.send(Ok(modify_event("templates/page.jinja")))
                .await
                .expect("send first event");
            settle().await;
            tokio::time::advance(debounce).await;
            settle().await;
            // First dispatch is parked; advance past the production bound.
            tokio::time::advance(bound).await;
            settle().await;
            // The loop must still process a subsequent event.
            tx.send(Ok(modify_event("templates/page.jinja")))
                .await
                .expect("send second event");
            settle().await;
            tokio::time::advance(debounce).await;
            settle().await;
            token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok());
        assert!(
            dropped.load(Ordering::SeqCst),
            "timed-out dispatch future must be dropped, not left to commit later"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "the loop must continue after a dispatch timeout"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_responsive_during_dispatch() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");

        let debounce = Duration::from_millis(50);
        let dev_map = make_dev_map(&[("t1", &["templates/page.jinja"])]);
        let provider = move || dev_map.clone();
        let reload_pass = reload_pass_counter(Arc::new(AtomicUsize::new(0)), Vec::new());

        let token = CancellationToken::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicBool::new(false));
        let dispatch: DispatchReload = {
            let calls = Arc::clone(&calls);
            let dropped = Arc::clone(&dropped);
            let token = token.clone();
            Box::new(move |_route_id: &str| {
                calls.fetch_add(1, Ordering::SeqCst);
                let guard = DropFlag(Arc::clone(&dropped));
                let token = token.clone();
                Box::pin(async move {
                    bounded_dispatch(
                        async move {
                            let _guard = guard;
                            futures::future::pending::<Result<(), CamelError>>().await
                        },
                        Duration::from_secs(60),
                        Some(&token),
                    )
                    .await
                }) as BoxFuture<'static, Result<(), CamelError>>
            })
        };

        let (tx, rx) = mpsc::channel(64);
        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Notify::new()),
            debounce,
            None,
        );

        let driver = async {
            tx.send(Ok(modify_event("templates/page.jinja")))
                .await
                .expect("send event");
            settle().await;
            tokio::time::advance(debounce).await;
            settle().await;
            // Dispatch is parked on a 60 s bound; cancellation must win long
            // before that bound elapses in virtual time. Return the instant
            // the cancel fired so the assertion below can prove the loop
            // stopped via the cancellation path, not the timeout path.
            token.cancel();
            tokio::time::Instant::now()
        };

        let (loop_result, cancelled_at) = futures::future::join(loop_fut, driver).await;
        let cancel_latency = tokio::time::Instant::now() - cancelled_at;
        assert!(loop_result.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(
            dropped.load(Ordering::SeqCst),
            "cancellation must drop the in-flight dispatch future"
        );
        assert!(
            cancel_latency < Duration::from_secs(30),
            "loop must stop via cancellation, not the 60 s dispatch timeout (took {cancel_latency:?})"
        );
    }

    /// Drive one debounced batch through the extracted loop and return the
    /// route ids it dispatched, in dispatch order.
    async fn drive_one_batch(
        dev_map: DevTargetMap,
        reload_pass: ReloadPass,
        events: Vec<Event>,
    ) -> Vec<String> {
        drive_one_batch_with_provider(move || dev_map.clone(), reload_pass, events).await
    }

    async fn drive_one_batch_with_provider<P>(
        provider: P,
        reload_pass: ReloadPass,
        events: Vec<Event>,
    ) -> Vec<String>
    where
        P: Fn() -> DevTargetMap + Send + Sync + 'static,
    {
        drive_one_batch_with_hook(provider, reload_pass, &noop_publish, events).await
    }

    async fn drive_one_batch_with_hook<P>(
        provider: P,
        reload_pass: ReloadPass,
        publish_script_sources: &(dyn Fn(&[String], &[String]) + Send + Sync),
        events: Vec<Event>,
    ) -> Vec<String>
    where
        P: Fn() -> DevTargetMap + Send + Sync + 'static,
    {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");

        let debounce = Duration::from_millis(50);
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let token = CancellationToken::new();
        let dispatch = dispatch_logger(Arc::clone(&dispatched), token.clone());

        let (tx, rx) = mpsc::channel(64);
        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            publish_script_sources,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Notify::new()),
            debounce,
            None,
        );

        let driver = async {
            for event in events {
                tx.send(Ok(event)).await.expect("send event");
            }
            settle().await;
            tokio::time::advance(debounce).await;
            settle().await;
            token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok());
        dispatched.lock().expect("dispatch log poisoned").clone()
    }

    fn route_file_event(path: &str) -> Event {
        make_event(&[path], EventKind::Create(notify::event::CreateKind::File))
    }

    #[tokio::test(start_paused = true)]
    async fn mixed_batch_dispatches_for_surviving_unrebuilt_route() {
        let dev_map = make_dev_map(&[("A", &["templates/a.jinja"]), ("B", &["templates/b.jinja"])]);
        let reload_pass = reload_pass_counter(Arc::new(AtomicUsize::new(0)), vec!["B".to_string()]);

        let dispatched = drive_one_batch(
            dev_map,
            reload_pass,
            vec![
                modify_event("templates/a.jinja"),
                route_file_event("routes/b.yaml"),
            ],
        )
        .await;

        assert_eq!(dispatched, vec!["A".to_string()]);
    }

    #[tokio::test(start_paused = true)]
    async fn mixed_batch_same_route_no_double_dispatch() {
        let dev_map = make_dev_map(&[("B", &["templates/b.jinja"])]);
        let reload_pass = reload_pass_counter(Arc::new(AtomicUsize::new(0)), vec!["B".to_string()]);

        let dispatched = drive_one_batch(
            dev_map,
            reload_pass,
            vec![
                modify_event("templates/b.jinja"),
                route_file_event("routes/b.yaml"),
            ],
        )
        .await;

        assert!(
            dispatched.is_empty(),
            "rebuilt route B must not receive a second dispatch, got {dispatched:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn partial_survival_skipped_and_failed_still_dispatch() {
        let dev_map = make_dev_map(&[
            ("A", &["templates/a.jinja"]),
            ("B", &["templates/b.jinja"]),
            ("C", &["templates/c.jinja"]),
        ]);
        // A was skipped and B failed to rebuild; only C was rebuilt.
        let reload_pass = reload_pass_counter(Arc::new(AtomicUsize::new(0)), vec!["C".to_string()]);

        let dispatched = drive_one_batch(
            dev_map,
            reload_pass,
            vec![
                modify_event("templates/a.jinja"),
                modify_event("templates/b.jinja"),
                modify_event("templates/c.jinja"),
                route_file_event("routes/c.yaml"),
            ],
        )
        .await;

        assert_eq!(dispatched, vec!["A".to_string(), "B".to_string()]);
    }

    #[tokio::test(start_paused = true)]
    async fn failed_discovery_still_dispatches_pending() {
        let dev_map = make_dev_map(&[("A", &["templates/a.jinja"]), ("B", &["templates/b.jinja"])]);
        let reload_pass: ReloadPass = Box::new(|| {
            Box::pin(async { Err(CamelError::Config("discovery failed".to_string())) })
        });

        let dispatched = drive_one_batch(
            dev_map,
            reload_pass,
            vec![
                modify_event("templates/a.jinja"),
                modify_event("templates/b.jinja"),
                route_file_event("routes/b.yaml"),
            ],
        )
        .await;

        assert_eq!(dispatched, vec!["A".to_string(), "B".to_string()]);
    }

    #[tokio::test(start_paused = true)]
    async fn no_action_pass_still_dispatches() {
        let dev_map = make_dev_map(&[("A", &["templates/a.jinja"])]);
        let reload_pass = reload_pass_counter(Arc::new(AtomicUsize::new(0)), Vec::new());

        let dispatched = drive_one_batch(
            dev_map,
            reload_pass,
            vec![
                modify_event("templates/a.jinja"),
                route_file_event("routes/a.yaml"),
            ],
        )
        .await;

        assert_eq!(dispatched, vec!["A".to_string()]);
    }

    // ── overflow recovery (Task 1.3) ────────────────────────────────────────

    #[tokio::test]
    async fn forward_watch_event_does_not_block_when_channel_full() {
        let (tx, mut rx) = mpsc::channel(64);
        for i in 0..64 {
            tx.try_send(Ok(make_event(
                &[&format!("/unrelated/{i}")],
                modify_content(),
            )))
            .expect("prefilled channel slot must be available");
        }
        let flag = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(Notify::new());

        let sender_tx = tx.clone();
        let sender_flag = Arc::clone(&flag);
        let sender_wake = Arc::clone(&wake);
        let (completion_tx, completion_rx) = std::sync::mpsc::channel();
        let sender = std::thread::spawn(move || {
            for _ in 0..5 {
                forward_watch_event(
                    &sender_tx,
                    Ok(make_event(&["/overflow"], modify_content())),
                    &sender_flag,
                    &sender_wake,
                );
            }
            completion_tx.send(()).expect("signal completion");
        });

        completion_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("forward_watch_event must not block when the channel is full");
        sender.join().expect("sender thread joined");

        assert!(flag.load(Ordering::Acquire), "overflow flag must be raised");

        for i in 0..64 {
            let received = rx.try_recv().expect("prefilled event must remain readable");
            let event = received.expect("prefilled event must be Ok");
            assert_eq!(
                event.paths,
                vec![PathBuf::from(format!("/unrelated/{i}"))],
                "queued events must drain in send order"
            );
        }
        assert!(
            matches!(rx.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
            "overflowing events must not be queued behind the filled buffer"
        );

        let mut notified = std::pin::pin!(wake.notified());
        let waker = futures::task::noop_waker();
        let mut cx = std::task::Context::from_waker(&waker);
        assert!(
            matches!(
                std::future::Future::poll(notified.as_mut(), &mut cx),
                std::task::Poll::Ready(())
            ),
            "notify_one permit must survive draining the channel (stored wake)"
        );
    }

    #[test]
    fn forward_watch_event_drops_access_events_without_arming_overflow() {
        let (tx, mut rx) = mpsc::channel(8);
        let flag = AtomicBool::new(false);
        let wake = Notify::new();

        forward_watch_event(
            &tx,
            Ok(make_event(
                &["routes/route.yaml"],
                EventKind::Access(notify::event::AccessKind::Open(
                    notify::event::AccessMode::Any,
                )),
            )),
            &flag,
            &wake,
        );

        assert!(
            matches!(rx.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
            "kind-rejected events must be dropped at the source, not queued"
        );
        assert!(
            !flag.load(Ordering::Acquire),
            "kind-rejected events must not arm the pending-rescan flag"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn forward_watch_event_rescan_notice_arms_recovery_and_is_not_queued() {
        let (tx, mut rx) = mpsc::channel(8);
        let flag = AtomicBool::new(false);
        let wake = Notify::new();

        forward_watch_event(
            &tx,
            Ok(Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)),
            &flag,
            &wake,
        );

        assert!(
            flag.load(Ordering::Acquire),
            "a rescan notice must arm the pending-rescan flag"
        );
        assert!(
            matches!(rx.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
            "a rescan notice must never be queued as an event"
        );
        tokio::time::timeout(Duration::from_secs(1), wake.notified())
            .await
            .expect("rescan notice must store a wake");
    }

    #[tokio::test(start_paused = true)]
    async fn rescan_notice_runs_one_recovery_pass() {
        let h = BackoffHarness::new(Duration::from_millis(20)).await;
        let (tx, mut rx) = mpsc::channel(8);

        // Deliver a rescan notice through the production callback: it arms the
        // flag and wake without queueing an event.
        forward_watch_event(
            &tx,
            Ok(Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)),
            &h.flag,
            &h.wake,
        );
        assert!(
            h.flag.load(Ordering::Acquire),
            "a rescan notice must arm the pending-rescan flag"
        );
        assert!(
            matches!(rx.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
            "a rescan notice must never be queued as an event"
        );

        let loop_fut = h.loop_fut(rx);
        let driver = async {
            settle().await;
            tokio::time::sleep(Duration::from_millis(1)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                1,
                "a rescan notice must run exactly one recovery pass"
            );
            assert!(
                !h.flag.load(Ordering::Acquire),
                "the recovery must consume the pending-rescan flag"
            );
            // Channel remains open: recovery settles with no second pass.
            tokio::time::sleep(Duration::from_millis(100)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                1,
                "the loop must settle after one recovery while the channel stays open"
            );
            assert!(!tx.is_closed(), "watcher must stay parked, not exit early");
            drop(tx);
            settle().await;
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
        assert_eq!(h.pass_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn forward_watch_event_still_forwards_create_modify_remove_and_errors() {
        let (tx, mut rx) = mpsc::channel(8);
        let flag = AtomicBool::new(false);
        let wake = Notify::new();

        let create = make_event(
            &["routes/create.yaml"],
            EventKind::Create(notify::event::CreateKind::File),
        );
        let modify = make_event(&["routes/modify.yaml"], modify_content());
        let remove = make_event(
            &["routes/remove.yaml"],
            EventKind::Remove(notify::event::RemoveKind::File),
        );

        forward_watch_event(&tx, Ok(create.clone()), &flag, &wake);
        forward_watch_event(&tx, Ok(modify.clone()), &flag, &wake);
        forward_watch_event(&tx, Ok(remove.clone()), &flag, &wake);
        forward_watch_event(
            &tx,
            Err(notify::Error::generic("test watcher error")),
            &flag,
            &wake,
        );

        assert_eq!(
            rx.try_recv()
                .expect("create event queued")
                .expect("create event Ok"),
            create,
            "create events must be queued in order"
        );
        assert_eq!(
            rx.try_recv()
                .expect("modify event queued")
                .expect("modify event Ok"),
            modify,
            "modify events must be queued in order"
        );
        assert_eq!(
            rx.try_recv()
                .expect("remove event queued")
                .expect("remove event Ok"),
            remove,
            "remove events must be queued in order"
        );
        let err = rx.try_recv().expect("watcher error queued");
        assert!(
            err.is_err(),
            "watcher errors must be queued unchanged after CRMR events"
        );
        assert!(
            !flag.load(Ordering::Acquire),
            "queued CRMR events and errors must not arm the flag"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn single_overflow_via_failed_send_recovers_exactly_once() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let debounce = Duration::from_millis(20);
        let dev_map = DevTargetMap::default();
        let provider = move || dev_map.clone();
        let pass_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&pass_calls), Vec::new());
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let token = CancellationToken::new();
        let dispatch = dispatch_logger(Arc::clone(&dispatched), token.clone());
        let flag = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(Notify::new());

        let (tx, rx) = mpsc::channel(8);
        for i in 0..8 {
            forward_watch_event(
                &tx,
                Ok(make_event(&[&format!("/noise/{i}")], modify_content())),
                &flag,
                &wake,
            );
        }
        assert!(
            !flag.load(Ordering::Acquire),
            "8 eligible events fit in capacity 8 without arming overflow"
        );
        forward_watch_event(
            &tx,
            Ok(make_event(&["/noise/overflow"], modify_content())),
            &flag,
            &wake,
        );
        assert!(
            flag.load(Ordering::Acquire),
            "the 9th failed send must arm the pending-rescan flag"
        );

        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::clone(&flag),
            Arc::clone(&wake),
            debounce,
            None,
        );

        let driver = async {
            settle().await;
            // Geometry (rc-03kjn): the overflow swap precedes the first
            // receive, so recovery runs first while the noise events drain.
            tokio::time::sleep(Duration::from_millis(1)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                pass_calls.load(Ordering::SeqCst),
                1,
                "one overflow must run exactly one recovery pass"
            );
            tokio::time::advance(debounce).await;
            settle().await;
            assert_eq!(
                pass_calls.load(Ordering::SeqCst),
                1,
                "one overflow must run exactly one recovery pass"
            );
            // A further bounded advance with the channel open must not run a
            // second recovery pass.
            tokio::time::advance(Duration::from_secs(1)).await;
            settle().await;
            assert_eq!(
                pass_calls.load(Ordering::SeqCst),
                1,
                "the pending-rescan flag must not re-arm after recovery"
            );
            assert!(
                !flag.load(Ordering::Acquire),
                "recovery must have cleared the pending-rescan flag"
            );
            token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
        assert_eq!(pass_calls.load(Ordering::SeqCst), 1);
    }

    /// Spawn the direct `run_reload_loop` harness on the current runtime with a
    /// 20 ms debounce, a 64-slot channel, and inert classification input. The
    /// returned sender feeds the loop; the caller blocks to receive its events.
    async fn spawn_direct_reload_loop(
        idle_tx: Option<watch::Sender<(u64, u64)>>,
    ) -> (
        CancellationToken,
        mpsc::Sender<notify::Result<Event>>,
        tokio::task::JoinHandle<Result<(), CamelError>>,
    ) {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let (tx, rx) = mpsc::channel(64);
        let token = CancellationToken::new();
        let shutdown = token.clone();
        let handle = tokio::spawn(async move {
            let dev_map = DevTargetMap::default();
            let provider = move || dev_map.clone();
            let pass_calls = Arc::new(AtomicUsize::new(0));
            let reload_pass = reload_pass_counter(Arc::clone(&pass_calls), Vec::new());
            let dispatched = Arc::new(Mutex::new(Vec::new()));
            let dispatch = dispatch_logger(Arc::clone(&dispatched), shutdown.clone());
            let flag = Arc::new(AtomicBool::new(false));
            let wake = Arc::new(Notify::new());
            let (parents_tx, _parents_rx) = watch::channel(Vec::new());
            run_reload_loop(
                rx,
                vec![PathBuf::from("routes")],
                ctx.runtime_execution_handle(),
                &provider,
                &reload_pass,
                &noop_publish,
                &dispatch,
                parents_tx,
                Some(shutdown),
                flag,
                wake,
                Duration::from_millis(20),
                idle_tx,
            )
            .await
        });
        (token, tx, handle)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_responsive_under_inert_event_stream() {
        // Phase 1 — traffic-consumed proof on the test-only idle seam: the loop
        // runs concurrently with a 1 ms inert stream. More than 64 successful
        // sends proves the receiver consumed capacity at least once; after the
        // producer is stopped and joined, an ack whose receive watermark covers
        // its final send proves every sent event was consumed before the ack
        // published.
        {
            let (idle_tx, idle_rx) = watch::channel((0u64, 0u64));
            let (token, tx, loop_handle) = spawn_direct_reload_loop(Some(idle_tx)).await;
            let keepalive = tx.clone();
            let stop_producer = CancellationToken::new();
            let producer_stop = stop_producer.clone();
            let sent_count = Arc::new(AtomicU64::new(0));
            let producer_sent = Arc::clone(&sent_count);
            let producer = tokio::spawn(async move {
                loop {
                    if producer_stop.is_cancelled() {
                        break;
                    }
                    if tx
                        .send(Ok(make_event(&["/noise/n"], modify_content())))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    producer_sent.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(1)).await; // allow-test-sleep: inert stream cadence
                }
            });

            // Channel capacity is 64: >64 successful sends prove the loop is
            // actively receiving. A loop that never polls `recv()` stalls at 64
            // and fails here instead of passing vacuously.
            wait_for_condition(
                || sent_count.load(Ordering::SeqCst) > 64,
                Duration::from_secs(5),
            )
            .await;
            let idle_seq_before_stop = idle_rx.borrow().0;
            stop_producer.cancel();
            tokio::time::timeout(Duration::from_secs(2), producer)
                .await
                .expect("inert producer must stop")
                .expect("inert producer panicked");
            let final_sent = sent_count.load(Ordering::SeqCst);
            // Send one final inert probe strictly after the producer stopped
            // and joined. The loop is parked idle (the channel has capacity),
            // so a timing-out send means the loop is not consuming.
            tokio::time::timeout(
                Duration::from_secs(1),
                keepalive.send(Ok(make_event(&["/noise/post-stop"], modify_content()))),
            )
            .await
            .expect("post-stop probe send must complete while the loop is parked")
            .expect("post-stop probe channel must be open");
            let target_watermark = final_sent + 1;
            // The keepalive sender keeps the channel open so the loop parks
            // after draining the consumed stream and the post-stop probe. An
            // ack covering that probe is post-stop by construction; requiring
            // a strictly newer sequence rejects any earlier quiet period.
            wait_for_condition(
                || {
                    let (seq, watermark) = *idle_rx.borrow();
                    watermark >= target_watermark && seq > idle_seq_before_stop
                },
                Duration::from_secs(5),
            )
            .await;
            token.cancel();
            let loop_result = tokio::time::timeout(Duration::from_secs(2), loop_handle)
                .await
                .expect("watcher must shut down within 2s after consuming the stream")
                .expect("loop task panicked");
            assert!(
                loop_result.is_ok(),
                "loop returned an error: {loop_result:?}"
            );
            drop(keepalive);
        }

        // Phase 2 — production shape (`idle_tx: None`): >64 successful sends
        // prove the loop is concurrently polling `recv()`, then cancellation is
        // requested mid-stream; the producer keeps running until the watcher
        // returns and closes the receiver.
        {
            let (token, tx, loop_handle) = spawn_direct_reload_loop(None).await;
            let sent_count = Arc::new(AtomicU64::new(0));
            let producer_sent = Arc::clone(&sent_count);
            let producer = tokio::spawn(async move {
                loop {
                    if tx
                        .send(Ok(make_event(&["/noise/n"], modify_content())))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    producer_sent.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(1)).await; // allow-test-sleep: inert stream cadence
                }
            });

            wait_for_condition(
                || sent_count.load(Ordering::SeqCst) > 64,
                Duration::from_secs(5),
            )
            .await;
            token.cancel();
            let loop_result = tokio::time::timeout(Duration::from_secs(2), loop_handle)
                .await
                .expect("watcher must shut down within 2s under an inert event stream")
                .expect("loop task panicked");
            assert!(
                loop_result.is_ok(),
                "loop returned an error: {loop_result:?}"
            );
            let producer_result = tokio::time::timeout(Duration::from_secs(2), producer)
                .await
                .expect("producer must stop after the loop returns");
            assert!(producer_result.is_ok(), "producer task panicked");
        }
    }

    #[tokio::test]
    async fn run_reload_loop_recovers_overflow_without_queued_event() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");

        let debounce = Duration::from_millis(20);
        let dev_map = make_dev_map(&[("r1", &["/tmpl/a.html"])]);
        let provider = move || dev_map.clone();
        let pass_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&pass_calls), Vec::new());
        let dispatch_calls = Arc::new(Mutex::new(Vec::new()));
        let token = CancellationToken::new();
        let dispatch = dispatch_logger(Arc::clone(&dispatch_calls), token.clone());
        let flag = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(Notify::new());

        let (tx, rx) = mpsc::channel(8);
        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::clone(&flag),
            Arc::clone(&wake),
            debounce,
            None,
        );

        let driver = async {
            settle().await;
            flag.store(true, Ordering::Release);
            wake.notify_one();
            wait_for_condition(
                || pass_calls.load(Ordering::SeqCst) >= 1,
                Duration::from_secs(2),
            )
            .await;
            drop(tx);
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
        assert_eq!(
            pass_calls.load(Ordering::SeqCst),
            1,
            "overflow alone must run exactly one recovery pass"
        );
        let dispatched = dispatch_calls.lock().expect("dispatch log poisoned");
        assert!(
            dispatched.iter().any(|route| route == "r1"),
            "recovery must attempt the registered template target: {dispatched:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn run_reload_loop_keeps_batch_on_stale_wake() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");

        let debounce = Duration::from_millis(20);
        let dev_map = make_dev_map(&[("r1", &["/tmpl/a.html"])]);
        let provider = move || dev_map.clone();
        let pass_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&pass_calls), vec!["r1".to_string()]);
        let dispatch_calls: InstantDispatchLog = Arc::new(Mutex::new(Vec::new()));
        let token = CancellationToken::new();
        let dispatch = instant_dispatch_logger(Arc::clone(&dispatch_calls), token.clone());
        let flag = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(Notify::new());

        let (tx, rx) = mpsc::channel(64);
        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::clone(&flag),
            Arc::clone(&wake),
            debounce,
            None,
        );

        let driver = async {
            // (a) loop parked at the first-event wait.
            settle().await;
            // (b) recovery via the first-event wake; the pass rebuilds r1, so
            // recovery dispatches nothing.
            flag.store(true, Ordering::Release);
            wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(1)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert!(
                pass_calls.load(Ordering::SeqCst) >= 1,
                "recovery wake must run at least one pass"
            );
            assert!(
                dispatch_calls
                    .lock()
                    .expect("dispatch log poisoned")
                    .is_empty(),
                "recovery must dispatch nothing when the only target was rebuilt"
            );
            // (c) later dev-target edit starts a batch; the frozen clock gives
            // a deterministic deadline.
            tx.send(Ok(make_event(&["/tmpl/a.html"], modify_content())))
                .await
                .expect("send edit");
            let t_send = tokio::time::Instant::now();
            settle().await;
            // (d) mid-drain.
            tokio::time::advance(Duration::from_millis(5)).await;
            // (e) stale wake with the flag false: keep the batch and its
            // original deadline.
            wake.notify_one();
            settle().await;
            assert!(
                dispatch_calls
                    .lock()
                    .expect("dispatch log poisoned")
                    .is_empty(),
                "stale wake must not flush the in-flight batch"
            );
            // (f) the original 20 ms deadline elapses.
            tokio::time::advance(Duration::from_millis(15)).await;
            settle().await;
            let dispatched = dispatch_calls
                .lock()
                .expect("dispatch log poisoned")
                .clone();
            assert_eq!(
                dispatched.len(),
                1,
                "stale wake must keep the batch; expected exactly one dispatch: {dispatched:?}"
            );
            let (route_id, instant) = &dispatched[0];
            assert_eq!(route_id, "r1", "dispatch must target r1");
            let elapsed = *instant - t_send;
            assert!(
                elapsed >= Duration::from_millis(20) && elapsed < Duration::from_millis(25),
                "dispatch must occur at the original 20 ms deadline, not early or reset to the wake: {elapsed:?}"
            );
            assert_eq!(
                pass_calls.load(Ordering::SeqCst),
                1,
                "stale wake must not run another pass"
            );
            // (g) a stale wake at the first-event wait neither runs a pass nor
            // dispatches.
            wake.notify_one();
            settle().await;
            tokio::time::advance(Duration::from_millis(1)).await;
            settle().await;
            assert_eq!(
                pass_calls.load(Ordering::SeqCst),
                1,
                "stale first-event wake must not run another pass"
            );
            assert_eq!(
                dispatch_calls.lock().expect("dispatch log poisoned").len(),
                1,
                "stale first-event wake must not dispatch"
            );
            token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
    }

    #[tokio::test]
    async fn run_reload_loop_recovers_dropped_dev_target_edit_behind_ignored_events() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");

        let debounce = Duration::from_millis(20);
        let dev_map = make_dev_map(&[("r1", &["/tmpl/a.html"]), ("r2", &["/tmpl/b.html"])]);
        let provider = move || dev_map.clone();
        let pass_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&pass_calls), vec!["r2".to_string()]);
        let dispatch_calls = Arc::new(Mutex::new(Vec::new()));
        let token = CancellationToken::new();
        let dispatch = dispatch_logger(Arc::clone(&dispatch_calls), token.clone());
        let flag = Arc::new(AtomicBool::new(false));
        let wake = Arc::new(Notify::new());

        let (tx, rx) = mpsc::channel(64);
        for _ in 0..64 {
            tx.try_send(Ok(make_event(&["/noise/n"], modify_content())))
                .expect("prefilled channel slot must be available");
        }
        for _ in 0..5 {
            forward_watch_event(
                &tx,
                Ok(make_event(&["/noise/n"], modify_content())),
                &flag,
                &wake,
            );
        }
        // The r1 dev-target edit is dropped after the queue filled: its path
        // identity is lost, so only recovery can cover r1.
        forward_watch_event(
            &tx,
            Ok(make_event(&["/tmpl/a.html"], modify_content())),
            &flag,
            &wake,
        );

        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            flag,
            wake,
            debounce,
            None,
        );

        let driver = async {
            wait_for_condition(
                || {
                    dispatch_calls
                        .lock()
                        .expect("dispatch log poisoned")
                        .iter()
                        .any(|route| route == "r1")
                },
                Duration::from_secs(2),
            )
            .await;
            tx.send(Ok(make_event(&["/tmpl/b.html"], modify_content())))
                .await
                .expect("send later r2 edit");
            wait_for_condition(
                || {
                    dispatch_calls
                        .lock()
                        .expect("dispatch log poisoned")
                        .iter()
                        .any(|route| route == "r2")
                },
                Duration::from_secs(2),
            )
            .await;
            drop(tx);
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
        let dispatched = dispatch_calls
            .lock()
            .expect("dispatch log poisoned")
            .clone();
        let r1_dispatches = dispatched.iter().filter(|route| *route == "r1").count();
        let r2_dispatches = dispatched.iter().filter(|route| *route == "r2").count();
        assert_eq!(
            r1_dispatches, 1,
            "recovery must dispatch r1 exactly once: {dispatched:?}"
        );
        assert_eq!(
            r2_dispatches, 1,
            "the later r2 edit must dispatch r2 exactly once: {dispatched:?}"
        );
        assert_eq!(
            pass_calls.load(Ordering::SeqCst),
            1,
            "only recovery may run a pass"
        );
    }

    // ── script sources (Task 3.1) ───────────────────────────────────────────

    #[test]
    fn classify_script_path_yields_script_source_class() {
        let dev_map = make_kinded_dev_map(&[("s1", "scripts/enrich.rhai", DevSourceKind::Script)]);
        let script_path = PathBuf::from("scripts/enrich.rhai");
        assert!(
            dev_map.script_routes_for(&script_path).contains("s1"),
            "the script source must map back to its route"
        );
        assert!(
            dev_map.routes_for(&script_path).is_empty(),
            "script sources must not appear as template targets"
        );

        let ev = make_event(&["scripts/enrich.rhai"], modify_content());
        let roots = vec![PathBuf::from("routes")];

        assert_eq!(
            classify_event(&ev, &dev_map, &roots),
            Some(EventClass::ScriptSource)
        );
    }

    #[test]
    fn classify_yaml_script_path_yields_script_source_not_route_file() {
        // A `.yaml` script source under a route root matches both the script
        // registry and the route-file extension check; the registry must win.
        let dev_map =
            make_kinded_dev_map(&[("s1", "routes/scripts/render.yaml", DevSourceKind::Script)]);
        let script_path = PathBuf::from("routes/scripts/render.yaml");
        assert!(
            dev_map.script_routes_for(&script_path).contains("s1"),
            "the script source must map back to its route"
        );
        assert!(
            dev_map.routes_for(&script_path).is_empty(),
            "script sources must not appear as template targets"
        );

        let ev = make_event(&["routes/scripts/render.yaml"], modify_content());
        let roots = vec![PathBuf::from("routes")];

        assert_eq!(
            classify_event(&ev, &dev_map, &roots),
            Some(EventClass::ScriptSource),
            "a tracked .yaml script source must not classify as RouteFile or DevTarget"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn script_event_triggers_full_reload_pass() {
        let dev_map = make_kinded_dev_map(&[("s1", "scripts/enrich.rhai", DevSourceKind::Script)]);
        let reload_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&reload_calls), Vec::new());

        let dispatched = drive_one_batch(
            dev_map,
            reload_pass,
            vec![modify_event("scripts/enrich.rhai")],
        )
        .await;

        assert_eq!(
            reload_calls.load(Ordering::SeqCst),
            1,
            "a script-only batch must run the full reload pass once"
        );
        assert!(
            dispatched.is_empty(),
            "a script source must not dispatch ReloadTemplates, got {dispatched:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn template_event_still_dispatches_reload_templates() {
        let dev_map = make_dev_map(&[("t1", &["templates/page.jinja"])]);
        let reload_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&reload_calls), Vec::new());

        let dispatched = drive_one_batch(
            dev_map,
            reload_pass,
            vec![modify_event("templates/page.jinja")],
        )
        .await;

        assert_eq!(
            reload_calls.load(Ordering::SeqCst),
            0,
            "a template-only batch must keep the per-route dispatch path"
        );
        assert_eq!(dispatched, vec!["t1".to_string()]);
    }

    #[tokio::test(start_paused = true)]
    async fn script_and_route_edit_in_one_batch_single_pass() {
        let dev_map = make_kinded_dev_map(&[("s1", "scripts/enrich.rhai", DevSourceKind::Script)]);
        let reload_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&reload_calls), Vec::new());

        drive_one_batch(
            dev_map,
            reload_pass,
            vec![
                modify_event("scripts/enrich.rhai"),
                route_file_event("routes/a.yaml"),
            ],
        )
        .await;

        assert_eq!(
            reload_calls.load(Ordering::SeqCst),
            1,
            "a mixed script+route batch must run exactly one reload pass"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn publish_hook_called_with_outcome_after_pass() {
        // A successful Remove appears in `removed`; a failed one does not,
        // because the route keeps running and keeps its script targets.
        let actions = vec![
            ReloadAction::Remove {
                route_id: "removed-ok".into(),
            },
            ReloadAction::Remove {
                route_id: "removed-failed".into(),
            },
        ];
        let errors = vec![super::ReloadError {
            route_id: "removed-failed".into(),
            action: "remove".into(),
            error: CamelError::RouteError("removal failed".to_string()),
        }];
        assert_eq!(
            derive_removed_route_ids(&actions, &errors),
            vec!["removed-ok".to_string()],
            "a failed removal must stay out of the removed set"
        );

        // Non-aborted pass: the hook sees exactly one (rebuilt, removed) pair.
        let published = Arc::new(Mutex::new(Vec::new()));
        let hook = publish_logger(Arc::clone(&published));
        let outcome = PassOutcome {
            rebuilt: vec!["rebuilt-1".to_string()],
            removed: vec!["removed-ok".to_string()],
            aborted: false,
        };
        let reload_pass: ReloadPass = Box::new(move || {
            let outcome = outcome.clone();
            Box::pin(async move { Ok(outcome) })
        });
        let dev_map = make_kinded_dev_map(&[("s1", "scripts/enrich.rhai", DevSourceKind::Script)]);
        let _ = drive_one_batch_with_hook(
            move || dev_map.clone(),
            reload_pass,
            &*hook,
            vec![modify_event("scripts/enrich.rhai")],
        )
        .await;
        assert_eq!(
            *published.lock().expect("publish log poisoned"),
            vec![(
                vec!["rebuilt-1".to_string()],
                vec!["removed-ok".to_string()]
            )],
            "a non-aborted pass must publish its outcome exactly once"
        );

        // Aborted pass: never publishes. A discovery failure says nothing
        // about which routes still run.
        let aborted_published = Arc::new(Mutex::new(Vec::new()));
        let aborted_hook = publish_logger(Arc::clone(&aborted_published));
        let aborted_pass: ReloadPass = Box::new(|| {
            Box::pin(async {
                Ok(PassOutcome {
                    rebuilt: Vec::new(),
                    removed: Vec::new(),
                    aborted: true,
                })
            })
        });
        let dev_map = make_kinded_dev_map(&[("s1", "scripts/enrich.rhai", DevSourceKind::Script)]);
        let _ = drive_one_batch_with_hook(
            move || dev_map.clone(),
            aborted_pass,
            &*aborted_hook,
            vec![modify_event("scripts/enrich.rhai")],
        )
        .await;
        assert!(
            aborted_published
                .lock()
                .expect("publish log poisoned")
                .is_empty(),
            "an aborted pass must never publish"
        );
    }

    /// Covers the production rebuilt-id derivation end-to-end against the real
    /// reload executor: only Add, Swap and Restart routes that did not error
    /// survive; Skip, Remove and the failed Swap are filtered out.
    #[tokio::test]
    async fn production_derivation_keeps_only_successful_rebuilds() {
        use camel_component_timer::TimerComponent;

        let mut ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        ctx.register_component(TimerComponent::new());
        ctx.start().await.expect("context start");

        // Seed the routes that Swap, Restart, Skip and Remove act on.
        for route_id in ["swapped", "restarted", "skipped", "removed"] {
            ctx.add_route_definition(
                RouteDefinition::new("timer:tick?period=50", Vec::new()).with_route_id(route_id),
            )
            .await
            .expect("seed route");
        }

        let actions = vec![
            ReloadAction::Add {
                route_id: "added".into(),
            },
            ReloadAction::Swap {
                route_id: "swapped".into(),
            },
            ReloadAction::Restart {
                route_id: "restarted".into(),
            },
            ReloadAction::Skip {
                route_id: "skipped".into(),
            },
            ReloadAction::Remove {
                route_id: "removed".into(),
            },
            // No matching definition: the executor reports an error, so this
            // candidate must not count as rebuilt.
            ReloadAction::Swap {
                route_id: "failed".into(),
            },
        ];
        let new_defs = vec![
            RouteDefinition::new("timer:tick?period=50", Vec::new()).with_route_id("added"),
            RouteDefinition::new("timer:tick?period=50", Vec::new()).with_route_id("swapped"),
            RouteDefinition::new("timer:tick?period=60", Vec::new()).with_route_id("restarted"),
        ];

        let errors = execute_reload_actions(
            actions.clone(),
            new_defs,
            &ctx.runtime_execution_handle(),
            Duration::from_secs(5),
            None,
        )
        .await;
        assert_eq!(
            errors.len(),
            1,
            "only the definition-less Swap may fail, got {errors:?}"
        );
        assert_eq!(errors[0].route_id, "failed");

        let mut rebuilt = derive_rebuilt_route_ids(&actions, &errors);
        rebuilt.sort();

        assert_eq!(
            rebuilt,
            vec![
                "added".to_string(),
                "restarted".to_string(),
                "swapped".to_string()
            ],
            "Skip, Remove and the errored rebuild must be excluded"
        );

        ctx.stop().await.expect("context stop");
    }

    #[tokio::test(start_paused = true)]
    async fn route_file_event_keeps_existing_behavior() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");

        let debounce = Duration::from_millis(50);
        let dev_map = DevTargetMap::default();
        let provider = move || dev_map.clone();
        let reload_calls = Arc::new(AtomicUsize::new(0));
        let reload_pass = reload_pass_counter(Arc::clone(&reload_calls), Vec::new());
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let token = CancellationToken::new();
        let dispatch = dispatch_logger(Arc::clone(&dispatched), token.clone());

        let (tx, rx) = mpsc::channel(64);
        let (parents_tx, _parents_rx) = watch::channel(Vec::new());
        let loop_fut = run_reload_loop(
            rx,
            vec![PathBuf::from("routes")],
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Notify::new()),
            debounce,
            None,
        );

        let driver = async {
            tx.send(Ok(make_event(
                &["routes/x.yaml"],
                EventKind::Create(notify::event::CreateKind::File),
            )))
            .await
            .expect("send route-file event");
            settle().await;
            tokio::time::advance(debounce).await;
            settle().await;
            token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok());
        assert_eq!(
            reload_calls.load(Ordering::SeqCst),
            1,
            "a route-file event must run the route pass exactly once"
        );
        assert!(
            dispatched.lock().expect("dispatch log poisoned").is_empty(),
            "no dev-target dispatch without a target map entry"
        );
    }

    // ── Task 2.4: re-derivation + subscription reconciliation ───────────────

    #[test]
    fn publish_parents_repeats_unchanged_snapshot() {
        let map = make_dev_map(&[("A", &["templates/a.jinja"])]);
        let route_roots: Vec<PathBuf> = Vec::new();
        let (tx, mut rx) = watch::channel(Vec::new());

        publish_parents(&tx, &map, &route_roots);
        let first = rx.borrow_and_update().clone();
        assert!(!first.is_empty(), "first publish must carry the parent dir");

        publish_parents(&tx, &map, &route_roots);
        assert!(
            rx.has_changed().expect("parents sender alive"),
            "an unchanged snapshot must still be published so failed \
             subscriptions retry"
        );
    }

    #[tokio::test]
    async fn watcher_ready_barrier() {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let (shutdown, ready_rx, version_rx, handle) = spawn_watcher(
            ctx.runtime_execution_handle(),
            Vec::new(),
            "ready-barrier-route".to_string(),
            || Ok(vec![]),
        );

        await_ready(ready_rx).await;
        assert!(
            *version_rx.borrow() >= 1,
            "initial reconciliation must be applied before the readiness signal"
        );

        stop_watcher(shutdown, handle).await;
    }

    #[tokio::test(start_paused = true)]
    async fn failed_route_pass_retains_surviving_targets() {
        let reg = fresh_registry();
        let good = FakeReloadTarget::new(
            "failed-pass-good",
            vec![PathBuf::from("templates/good.jinja")],
        );
        let bad = FakeReloadTarget::new(
            "failed-pass-bad",
            vec![PathBuf::from("templates/bad.jinja")],
        );
        let _good = reg.register(good.as_dyn());
        let _bad = reg.register(bad.as_dyn());

        let provider =
            move || DevTargetMap::from_sources(&template_kind_sources(reg.route_watch_sources()));
        let reload_pass: ReloadPass = Box::new(|| {
            Box::pin(async { Err(CamelError::Config("discovery failed".to_string())) })
        });

        let dispatched = drive_one_batch_with_provider(
            provider,
            reload_pass,
            vec![
                modify_event("templates/good.jinja"),
                route_file_event("routes/x.yaml"),
            ],
        )
        .await;

        assert_eq!(
            dispatched,
            vec!["failed-pass-good".to_string()],
            "the surviving target must dispatch even after a failed route pass"
        );
        let map = DevTargetMap::from_sources(&template_kind_sources(reg.route_watch_sources()));
        assert!(
            !map.routes_for(&PathBuf::from("templates/good.jinja"))
                .is_empty(),
            "good route source must survive re-derivation"
        );
        assert!(
            !map.routes_for(&PathBuf::from("templates/bad.jinja"))
                .is_empty(),
            "bad route source must survive re-derivation"
        );
    }

    #[tokio::test]
    async fn rederive_after_committed_reload_picks_up_new_closure_file() {
        let reg = fresh_registry();
        let old = PathBuf::from("templates/page.jinja");
        let new = PathBuf::from("templates/part/head.jinja");
        let target = FakeReloadTarget::new("rederive-route", vec![old.clone()]);
        target.set_pending(vec![old.clone(), new.clone()]);
        let _guard = reg.register(target.as_dyn());

        let provider =
            move || DevTargetMap::from_sources(&template_kind_sources(reg.route_watch_sources()));
        let reload_pass = reload_pass_counter(Arc::new(AtomicUsize::new(0)), Vec::new());
        let dispatch: DispatchReload = Box::new(move |_route_id: &str| {
            Box::pin(async move { reg.reload_route("rederive-route").await })
        });

        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let token = CancellationToken::new();
        let shutdown = token.clone();
        let (tx, rx) = mpsc::channel(64);
        let (parents_tx, mut parents_rx) = watch::channel(Vec::new());
        let handle = tokio::spawn(async move {
            run_reload_loop(
                rx,
                vec![PathBuf::from("routes")],
                ctx.runtime_execution_handle(),
                &provider,
                &reload_pass,
                &noop_publish,
                &dispatch,
                parents_tx,
                Some(shutdown),
                Arc::new(AtomicBool::new(false)),
                Arc::new(Notify::new()),
                Duration::from_millis(20),
                None,
            )
            .await
        });

        tx.send(Ok(modify_event("templates/page.jinja")))
            .await
            .expect("send tracked event");

        let published = tokio::time::timeout(
            Duration::from_secs(2),
            parents_rx.wait_for(|dirs| dirs.iter().any(|dir| dir.ends_with("templates/part"))),
        )
        .await
        .expect("post-commit re-derivation must publish the new parent dir");
        assert!(published.is_ok(), "parents channel closed");

        let map = DevTargetMap::from_sources(&template_kind_sources(reg.route_watch_sources()));
        assert!(
            !map.routes_for(&new).is_empty(),
            "re-derived map must route the newly committed closure file"
        );

        token.cancel();
        let result = tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("loop did not stop")
            .expect("loop task panicked");
        assert!(result.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn per_commit_rederivation_publishes_before_later_route_stalls() {
        let reg = fresh_registry();
        let tmp = tempfile::tempdir().expect("temp dir");
        let a_old = tmp.path().join("awatch/page.jinja");
        let a_new = tmp.path().join("awatch/grown/part.jinja");
        let a_new_parent = tmp.path().join("awatch/grown");
        let b_source = tmp.path().join("bwatch/page.jinja");

        let route_a = "a-growth-route";
        let route_b = "b-stall-route";

        // Route A grows its closure into a new parent dir when it commits.
        let target_a = FakeReloadTarget::new(route_a, vec![a_old.clone()]);
        target_a.set_pending(vec![a_old.clone(), a_new.clone()]);
        let _guard_a = reg.register(target_a.as_dyn());

        // Route B never changes its closure; it only stalls on dispatch.
        let target_b = FakeReloadTarget::new(route_b, vec![b_source.clone()]);
        let _guard_b = reg.register(target_b.as_dyn());

        let provider =
            move || DevTargetMap::from_sources(&template_kind_sources(reg.route_watch_sources()));
        let reload_pass = reload_pass_counter(Arc::new(AtomicUsize::new(0)), Vec::new());

        let token = CancellationToken::new();
        let (started_tx, mut started_rx) = watch::channel(false);
        let (release_tx, release_rx) = watch::channel(false);
        let b_completed = Arc::new(AtomicBool::new(false));

        let dispatch: DispatchReload = {
            let b_completed = Arc::clone(&b_completed);
            let shutdown = token.clone();
            Box::new(move |route_id: &str| {
                if route_id == route_b {
                    let _ = started_tx.send(true);
                    let mut released = release_rx.clone();
                    let b_completed = Arc::clone(&b_completed);
                    let shutdown = shutdown.clone();
                    Box::pin(async move {
                        // Park under the production dispatch bound; the test
                        // releases B only after asserting A's publication.
                        let result = bounded_dispatch(
                            async move {
                                let _ = released.wait_for(|released| *released).await;
                                Ok(())
                            },
                            test_dispatch_bound(route_b),
                            Some(&shutdown),
                        )
                        .await;
                        b_completed.store(true, Ordering::SeqCst);
                        result
                    })
                } else {
                    let route_id = route_id.to_string();
                    Box::pin(async move { reg.reload_route(&route_id).await })
                }
            })
        };

        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let (tx, rx) = mpsc::channel(64);
        let (parents_tx, parents_rx) = watch::channel(Vec::new());
        let debounce = Duration::from_millis(20);
        let loop_fut = run_reload_loop(
            rx,
            Vec::new(),
            ctx.runtime_execution_handle(),
            &provider,
            &reload_pass,
            &noop_publish,
            &dispatch,
            parents_tx,
            Some(token.clone()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Notify::new()),
            debounce,
            None,
        );

        let driver = async {
            tx.send(Ok(modify_event(a_old.to_str().expect("utf-8 test path"))))
                .await
                .expect("send A event");
            tx.send(Ok(modify_event(
                b_source.to_str().expect("utf-8 test path"),
            )))
            .await
            .expect("send B event");
            settle().await;
            tokio::time::advance(debounce).await;
            settle().await;

            // A is dispatched first (BTreeSet order) and B is now parked in
            // its bounded dispatch. Waiting for B to start proves the loop
            // reached it without advancing past A's commit.
            let started = started_rx.wait_for(|started| *started).await;
            assert!(started.is_ok(), "route B dispatch never started");

            let published = parents_rx.borrow().clone();
            assert!(
                published.iter().any(|dir| dir == &a_new_parent),
                "A's new parent must be published before B completes, got {published:?}"
            );
            assert!(
                !b_completed.load(Ordering::SeqCst),
                "B must still be parked when A's growth is published"
            );

            release_tx.send(true).expect("release B");
            settle().await;
            token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok());
        assert!(
            b_completed.load(Ordering::SeqCst),
            "released B dispatch must complete"
        );
    }

    #[tokio::test]
    async fn replace_then_edit_still_dispatches() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let source = tmp.path().join("page.jinja");
        fs::write(&source, "v1").expect("seed source");

        let route = "replace-then-edit-route";
        let target = FakeReloadTarget::new(route, vec![source.clone()]);
        let commits = Arc::clone(&target.commits);
        let _guard = TemplateReloadRegistry::global().register(target.as_dyn());

        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let (shutdown, ready_rx, _version_rx, handle) = spawn_watcher(
            ctx.runtime_execution_handle(),
            Vec::new(),
            route.to_string(),
            || Ok(vec![]),
        );
        await_ready(ready_rx).await;

        // Atomic replace: write a sibling then rename it over the target.
        let sibling = tmp.path().join("page.jinja.replacement");
        fs::write(&sibling, "v2").expect("write sibling");
        fs::rename(&sibling, &source).expect("rename over target");
        wait_for_condition(
            || commits.load(Ordering::SeqCst) >= 1,
            Duration::from_secs(3),
        )
        .await;

        fs::write(&source, "v3").expect("edit target");
        wait_for_condition(
            || commits.load(Ordering::SeqCst) >= 2,
            Duration::from_secs(3),
        )
        .await;
        assert_eq!(
            commits.load(Ordering::SeqCst),
            2,
            "replace then edit must yield exactly two dispatches"
        );

        stop_watcher(shutdown, handle).await;
    }

    #[tokio::test]
    async fn new_parent_subscribed_after_closure_growth() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let watch_a = tmp.path().join("watch_a");
        let watch_b = tmp.path().join("watch_b");
        fs::create_dir_all(&watch_a).expect("create watch_a");
        fs::create_dir_all(&watch_b).expect("create watch_b");
        let a_source = watch_a.join("page.jinja");
        let b_source = watch_b.join("new.jinja");
        fs::write(&a_source, "a1").expect("seed a");
        fs::write(&b_source, "b1").expect("seed b");

        let route = "growth-target-route";
        let target = FakeReloadTarget::new(route, vec![a_source.clone()]);
        target.set_pending(vec![a_source.clone(), b_source.clone()]);
        let commits = Arc::clone(&target.commits);
        let _guard = TemplateReloadRegistry::global().register(target.as_dyn());

        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let (shutdown, ready_rx, mut version_rx, handle) = spawn_watcher(
            ctx.runtime_execution_handle(),
            Vec::new(),
            route.to_string(),
            || Ok(vec![]),
        );
        await_ready(ready_rx).await;
        let base_version = *version_rx.borrow();

        fs::write(&a_source, "a2").expect("edit tracked source");
        wait_for_condition(
            || commits.load(Ordering::SeqCst) >= 1,
            Duration::from_secs(3),
        )
        .await;
        assert_eq!(
            commits.load(Ordering::SeqCst),
            1,
            "first edit must dispatch exactly once"
        );

        // The commit grew the closure into watch_b/, so the wrapper must have
        // reconciled a subscription there before we write.
        await_version_after(&mut version_rx, base_version).await;

        fs::write(&b_source, "b2").expect("edit newly watched source");
        wait_for_condition(
            || commits.load(Ordering::SeqCst) >= 2,
            Duration::from_secs(3),
        )
        .await;

        stop_watcher(shutdown, handle).await;
    }

    #[tokio::test]
    async fn route_pass_growth_subscribes_new_parent() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let watch_a = tmp.path().join("watch_a");
        let watch_b = tmp.path().join("watch_b");
        let routes = tmp.path().join("routes");
        fs::create_dir_all(&watch_a).expect("create watch_a");
        fs::create_dir_all(&watch_b).expect("create watch_b");
        fs::create_dir_all(&routes).expect("create routes");
        let a_source = watch_a.join("page.jinja");
        let b_source = watch_b.join("new.jinja");
        fs::write(&a_source, "a1").expect("seed a");
        fs::write(&b_source, "b1").expect("seed b");

        let route = "route-pass-growth-route";
        let target = FakeReloadTarget::new(route, vec![a_source.clone()]);
        target.set_pending(vec![a_source.clone(), b_source.clone()]);
        let commits = Arc::clone(&target.commits);
        let _guard = TemplateReloadRegistry::global().register(target.as_dyn());

        // The fake's committed closure grows when the route pass runs.
        let discover_target = Arc::clone(&target);
        let discover = move || {
            discover_target.install_pending();
            Ok(vec![])
        };

        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let (shutdown, ready_rx, mut version_rx, handle) = spawn_watcher(
            ctx.runtime_execution_handle(),
            vec![routes.clone()],
            route.to_string(),
            discover,
        );
        await_ready(ready_rx).await;
        let base_version = *version_rx.borrow();

        fs::write(routes.join("r.yaml"), "routes: []").expect("write route file");
        await_version_after(&mut version_rx, base_version).await;

        // The route-pass re-derivation must have reconciled watch_b/.
        fs::write(&b_source, "b2").expect("edit newly watched source");
        wait_for_condition(
            || commits.load(Ordering::SeqCst) >= 1,
            Duration::from_secs(3),
        )
        .await;

        stop_watcher(shutdown, handle).await;
    }

    /// Spec scenario 4: a discovery failure after the seed aborts the pass —
    /// the seeded route keeps running, nothing is published, and the WARN is
    /// entirely the fixed class-only shape.
    ///
    /// Real time, real filesystem: the 20ms debounce elapses naturally and the
    /// 2s helper timeouts fail fast. The whole lifecycle runs on a dedicated
    /// current-thread runtime inside a synchronous `capture_logs` closure so
    /// the thread-local fmt subscriber spans the spawned watcher task's WARN
    /// (a current-thread runtime polls every spawned task on this thread).
    #[test]
    fn aborted_discovery_pass_keeps_seeded_route_and_publishes_nothing() {
        ensure_global_tracing_default();

        let captured = camel_component_api::test_support::log_capture::capture_logs(|| {
            let tmp = tempfile::tempdir().expect("temp dir");
            let routes = tmp.path().join("routes");
            fs::create_dir_all(&routes).expect("create routes");

            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build current-thread runtime");

            runtime.block_on(async {
                let mut ctx = CamelContext::builder()
                    .build()
                    .await
                    .expect("context build");
                ctx.register_component(camel_component_direct::DirectComponent::new());
                ctx.start().await.expect("context start");
                let controller = ctx.runtime_execution_handle();

                // Stateful stub: pass 1 seeds the canonical minimal route;
                // pass 2 returns the exact payload `flatten_discovery_error`
                // produces (Display renders `Route error: <payload>`).
                let calls = Arc::new(AtomicUsize::new(0));
                let discover_calls = Arc::clone(&calls);
                let discover = move || {
                    if discover_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        Ok(vec![
                            RouteDefinition::new("direct://seed", vec![]).with_route_id("seeded"),
                        ])
                    } else {
                        Err(CamelError::RouteError(
                            "routes/api.yaml (yaml_parse)".to_string(),
                        ))
                    }
                };

                let published: PublishLog = Arc::new(Mutex::new(Vec::new()));
                let publish = publish_logger(Arc::clone(&published));
                let route_id = "seeded".to_string();
                let provider = move || {
                    template_kind_sources(
                        TemplateReloadRegistry::global()
                            .route_watch_sources()
                            .into_iter()
                            .filter(|(route, _)| route.as_str() == route_id.as_str())
                            .collect::<Vec<(String, Vec<PathBuf>)>>(),
                    )
                };

                let (ready_tx, ready_rx) = watch::channel(false);
                let (version_tx, mut version_rx) = watch::channel(0u64);
                let shutdown = CancellationToken::new();
                let handle = tokio::spawn(watch_and_reload_with_barriers(
                    vec![routes.clone()],
                    controller.clone(),
                    discover,
                    provider,
                    publish,
                    Some(shutdown.clone()),
                    Duration::from_millis(50),
                    Duration::from_millis(20),
                    ready_tx,
                    version_tx,
                ));

                await_ready(ready_rx).await;
                // The watcher sends version 1 before readiness: baseline AFTER
                // await_ready or the seed pass is mistaken for readiness.
                let base_version = *version_rx.borrow();

                fs::write(routes.join("first.yaml"), "").expect("seed route file");
                await_version_after(&mut version_rx, base_version).await;

                // Pass 1 applied the seed and published it exactly once.
                let after_seed = controller
                    .runtime_route_ids()
                    .await
                    .expect("runtime route ids after seed");
                assert!(
                    after_seed.iter().any(|id| id == "seeded"),
                    "pass 1 must apply the seeded route: {after_seed:?}"
                );
                {
                    let log = published.lock().expect("publish log poisoned");
                    assert_eq!(log.len(), 1, "pass 1 must publish exactly once: {log:?}");
                    assert_eq!(log[0].0, vec!["seeded".to_string()]);
                    assert!(log[0].1.is_empty(), "pass 1 removes nothing: {log:?}");
                }

                let base_version = *version_rx.borrow();
                fs::write(routes.join("second.yaml"), "").expect("failing route file");
                await_version_after(&mut version_rx, base_version).await;

                // Pass 2 aborted: the seed survives and nothing is published.
                let after_failure = controller
                    .runtime_route_ids()
                    .await
                    .expect("runtime route ids after aborted pass");
                assert!(
                    after_failure.iter().any(|id| id == "seeded"),
                    "aborted pass must keep the seeded route: {after_failure:?}"
                );
                assert_eq!(
                    published.lock().expect("publish log poisoned").len(),
                    1,
                    "an aborted pass must publish nothing"
                );

                stop_watcher(shutdown, handle).await;
                ctx.stop().await.expect("context stop");
            });
        });

        let expected = "hot-reload: route discovery failed (reload aborted): \
                        Route error: routes/api.yaml (yaml_parse)";

        let abort_lines: Vec<&str> = captured
            .lines()
            .filter(|line| line.contains("route discovery failed"))
            .collect();
        assert_eq!(
            abort_lines.len(),
            1,
            "exactly one abort line, no duplicate: {captured}"
        );

        let warn_abort_lines: Vec<&str> = captured
            .lines()
            .filter(|line| line.contains(" WARN ") && line.contains("route discovery failed"))
            .collect();
        assert_eq!(
            warn_abort_lines.len(),
            1,
            "exactly one discovery-abort WARN: {captured}"
        );
        assert!(
            warn_abort_lines[0].ends_with(expected),
            "WARN message must be entirely the fixed shape (no appended payload): {}",
            warn_abort_lines[0]
        );

        // No document-derived detail may appear in the capture.
        assert!(
            !captured.contains("step 'to'"),
            "capture must not carry document step text: {captured}"
        );
        assert!(
            !captured.contains("URI '"),
            "capture must not carry document URI text: {captured}"
        );
    }

    #[tokio::test]
    async fn startup_overflow_before_remaining_registration_stays_responsive() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let root_a = tmp.path().join("root_a");
        let root_b = tmp.path().join("root_b");
        fs::create_dir_all(&root_a).expect("create root_a");
        fs::create_dir_all(&root_b).expect("create root_b");
        fs::write(root_a.join("route.yaml"), "routes: []").expect("seed route file");
        let tracked_path = root_a.join("tracked.jinja");
        fs::write(&tracked_path, "v1").expect("seed tracked template");

        let route_id = e2e_route_id();
        let target = FakeReloadTarget::new(&route_id, vec![tracked_path.clone()]);
        let commits = Arc::clone(&target.commits);
        let _guard = TemplateReloadRegistry::global().register(target.as_dyn());

        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let state = SaturationState::new();
        let handler_slot = Arc::clone(&state.handler_slot);
        let shutdown = CancellationToken::new();
        let SaturationWatcherHandle {
            ready_rx,
            completion_rx,
            join,
        } = spawn_saturation_watcher(
            ctx.runtime_execution_handle(),
            vec![root_a, root_b],
            route_id,
            state,
            shutdown.clone(),
        );

        await_ready(ready_rx).await;

        // Recovery after the registration overflow dispatches the registered
        // target, proving service was restored.
        wait_for_condition(
            || commits.load(Ordering::SeqCst) >= 1,
            Duration::from_secs(5),
        )
        .await;
        let base = commits.load(Ordering::SeqCst);

        {
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(&tracked_path)
                .expect("open tracked template");
            file.write_all(b"<!-- marker -->")
                .expect("append marker to tracked template");
        }
        {
            let mut slot = handler_slot.lock().expect("handler slot poisoned");
            let handler = slot.as_mut().expect("watcher handler captured");
            handler.handle_event(Ok(modify_event(
                tracked_path.to_str().expect("utf-8 test path"),
            )));
        }

        // The emitted edit is the only commit source after `base`.
        wait_for_condition(
            || commits.load(Ordering::SeqCst) > base,
            Duration::from_secs(5),
        )
        .await;

        shutdown.cancel();
        let result = completion_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher did not terminate after shutdown");
        assert!(result.is_ok(), "watcher returned an error: {result:?}");
        join.join().expect("watcher thread panicked");
    }

    #[tokio::test]
    async fn shutdown_with_full_channel_completes_bounded() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let root_a = tmp.path().join("root_a");
        let root_b = tmp.path().join("root_b");
        fs::create_dir_all(&root_a).expect("create root_a");
        fs::create_dir_all(&root_b).expect("create root_b");
        fs::write(root_a.join("route.yaml"), "routes: []").expect("seed route file");
        let tracked_path = root_a.join("tracked.jinja");
        fs::write(&tracked_path, "v1").expect("seed tracked template");

        let route_id = e2e_route_id();
        let target = FakeReloadTarget::new(&route_id, vec![tracked_path.clone()]);
        let commits = Arc::clone(&target.commits);
        let _guard = TemplateReloadRegistry::global().register(target.as_dyn());

        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let shutdown = CancellationToken::new();
        let state = SaturationState::new();
        let watch_calls = Arc::clone(&state.watch_calls);
        *state.cancel_hook.lock().expect("cancel hook poisoned") = Some(shutdown.clone());
        let SaturationWatcherHandle {
            completion_rx,
            join,
            ..
        } = spawn_saturation_watcher(
            ctx.runtime_execution_handle(),
            vec![root_a, root_b],
            route_id,
            state,
            shutdown,
        );

        // The cancel hook fires from the second watch() after the first call
        // left the channel saturated.
        let result = completion_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher did not terminate after shutdown");
        assert!(result.is_ok(), "watcher returned an error: {result:?}");
        assert_eq!(
            watch_calls.load(Ordering::SeqCst),
            2,
            "both watch calls must complete so the cancel hook fires on a saturated channel"
        );
        assert_eq!(
            commits.load(Ordering::SeqCst),
            0,
            "cancellation must precede recovery and dispatch; nothing may commit"
        );
        join.join().expect("watcher thread panicked");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn real_fs_burst_over_64_folders_stays_responsive() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let root = tmp.path().to_path_buf();
        let mut dirs = Vec::with_capacity(70);
        for i in 0..70 {
            let dir = root.join(format!("d{i:02}"));
            fs::create_dir_all(&dir).expect("create burst subdir");
            dirs.push(dir);
        }
        fs::write(root.join("route.yaml"), "routes: []").expect("seed route file");
        let tracked_path = root.join("tracked.jinja");
        fs::write(&tracked_path, "v1").expect("seed tracked template");

        let route_id = format!("burst-{}", e2e_route_id());
        let target = FakeReloadTarget::new(&route_id, vec![tracked_path.clone()]);
        target.set_tracked_path(tracked_path.clone());
        let _guard = TemplateReloadRegistry::global().register(target.as_dyn());

        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let (shutdown, ready_rx, _version_rx, handle) = spawn_watcher(
            ctx.runtime_execution_handle(),
            vec![root.clone()],
            route_id,
            || Ok(vec![]),
        );
        await_ready(ready_rx).await;

        // (a) Real-fs burst: one `.txt` create per subdir (>64 ignored events).
        for (i, dir) in dirs.iter().enumerate() {
            fs::write(dir.join(format!("blip-{i:02}.txt")), "x").expect("write burst file");
        }

        // (c) Append a unique marker to the tracked template (DevTarget event).
        let marker = format!(
            "burst-edit-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before unix epoch")
                .as_nanos()
        );
        {
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(&tracked_path)
                .expect("open tracked template");
            file.write_all(marker.as_bytes())
                .expect("append marker to tracked template");
        }

        // (d) Content-attributed delivery: only a commit whose snapshot carries
        // the post-burst marker proves the watcher stayed responsive.
        let marker_bytes = marker.as_bytes();
        wait_for_condition(
            || {
                target
                    .commit_payloads
                    .lock()
                    .expect("commit payload log poisoned")
                    .iter()
                    .any(|payload| {
                        payload
                            .windows(marker_bytes.len())
                            .any(|window| window == marker_bytes)
                    })
            },
            Duration::from_secs(5),
        )
        .await;
        {
            let payloads = target
                .commit_payloads
                .lock()
                .expect("commit payload log poisoned");
            assert!(
                payloads.iter().any(|payload| {
                    payload
                        .windows(marker_bytes.len())
                        .any(|window| window == marker_bytes)
                }),
                "no committed payload carried the post-burst marker {marker}; recorded {} commit(s)",
                payloads.len()
            );
        }

        stop_watcher(shutdown, handle).await;
    }

    /// Spawn the factory watcher with a real notify watcher and the test-only
    /// loop-idle quiesce-timer seam, awaiting the readiness barrier before
    /// returning. Production paths pass `None` for that seam and stay on the
    /// original `recv().await` select without a timer branch. The idle payload
    /// is `(ack_sequence, received_watermark)`.
    async fn spawn_idle_watch_watcher<F, D, P>(
        watch_dirs: Vec<PathBuf>,
        discover_fn: F,
        dev_provider: D,
        publish_script_sources: P,
    ) -> (
        CancellationToken,
        watch::Receiver<(u64, u64)>,
        tokio::task::JoinHandle<Result<(), CamelError>>,
    )
    where
        F: Fn() -> Result<Vec<RouteDefinition>, CamelError> + Send + Sync + 'static,
        D: Fn() -> Vec<(String, Vec<(PathBuf, DevSourceKind)>)> + Send + Sync + 'static,
        P: Fn(&[String], &[String]) + Send + Sync + 'static,
    {
        let (idle_tx, idle_rx) = watch::channel((0u64, 0u64));
        let (shutdown, handle) = spawn_idle_watch_watcher_with_idle_tx(
            watch_dirs,
            discover_fn,
            dev_provider,
            publish_script_sources,
            idle_tx,
        )
        .await;
        (shutdown, idle_rx, handle)
    }

    /// Variant of [`spawn_idle_watch_watcher`] for tests that own the idle
    /// channel themselves: forwards `idle_tx` to the factory watcher and
    /// returns without creating or returning a receiver.
    async fn spawn_idle_watch_watcher_with_idle_tx<F, D, P>(
        watch_dirs: Vec<PathBuf>,
        discover_fn: F,
        dev_provider: D,
        publish_script_sources: P,
        idle_tx: watch::Sender<(u64, u64)>,
    ) -> (
        CancellationToken,
        tokio::task::JoinHandle<Result<(), CamelError>>,
    )
    where
        F: Fn() -> Result<Vec<RouteDefinition>, CamelError> + Send + Sync + 'static,
        D: Fn() -> Vec<(String, Vec<(PathBuf, DevSourceKind)>)> + Send + Sync + 'static,
        P: Fn(&[String], &[String]) + Send + Sync + 'static,
    {
        let ctx = CamelContext::builder()
            .build()
            .await
            .expect("context build");
        let (ready_tx, ready_rx) = watch::channel(false);
        let (version_tx, _version_rx) = watch::channel(0u64);
        let shutdown = CancellationToken::new();
        let handle = tokio::spawn(watch_and_reload_with_barriers_and_factory(
            watch_dirs,
            ctx.runtime_execution_handle(),
            discover_fn,
            dev_provider,
            publish_script_sources,
            Some(shutdown.clone()),
            Duration::from_millis(50),
            Duration::from_millis(20),
            ready_tx,
            version_tx,
            |handler| {
                Ok(Box::new(RecommendedWatcher::new(
                    handler,
                    notify::Config::default(),
                )?))
            },
            Some(idle_tx),
        ));
        await_ready(ready_rx).await;
        (shutdown, handle)
    }

    /// Overwrite an existing file in place with ONE `Write::write` syscall and
    /// NO `O_TRUNC`. On Linux inotify, `O_TRUNC` open emits its own `Modify`
    /// before the write's `Modify`, and under scheduler delay those two
    /// reload-kind events can straddle the 20 ms debounce and run a second
    /// pass (`design.md` §Probe, §Fix). Callers must not shrink the file.
    fn overwrite_single_write(path: &Path, body: &[u8]) {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open for single-write edit");
        let written = file.write(body).expect("single-write edit");
        assert_eq!(
            written,
            body.len(),
            "single-write edit must complete in one write syscall"
        );
        drop(file);
        assert_eq!(
            fs::read(path).expect("read back single-write edit"),
            body,
            "single-write edit must leave exactly the requested bytes"
        );
    }

    #[test]
    fn overwrite_single_write_replaces_bytes_in_place() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let path = tmp.path().join("route.yaml");
        fs::write(&path, b"routes: []").expect("seed");
        overwrite_single_write(&path, b"routes: []\nedited: true");
        assert_eq!(fs::read(&path).expect("read"), b"routes: []\nedited: true");
    }

    #[test]
    #[should_panic(expected = "single-write edit must leave exactly the requested bytes")]
    fn overwrite_single_write_rejects_shrinking_body() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let path = tmp.path().join("route.yaml");
        fs::write(&path, b"routes: []\nedited: true").expect("seed");
        overwrite_single_write(&path, b"edited: true");
    }

    /// 65 subdirs `d00`..`d64`, each holding a route yaml.
    fn seed_65_route_folders(root: &Path) -> Vec<PathBuf> {
        let mut route_files = Vec::with_capacity(65);
        for i in 0..65 {
            let dir = root.join(format!("d{i:02}"));
            fs::create_dir_all(&dir).expect("create subdir");
            let route_file = dir.join("route.yaml");
            fs::write(&route_file, "routes: []").expect("seed route");
            route_files.push(route_file);
        }
        route_files
    }

    /// 65 folders, no trigger: zero passes in a quiet window.
    ///
    /// An FSEvents startup wave may legitimately move counters before the
    /// drained ack, so the contract is no movement across the post-drain
    /// window.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn over_64_folders_settles_zero_passes_in_quiet_window() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let root = tmp.path().to_path_buf();
        let route_files = seed_65_route_folders(&root);

        let route_id = e2e_route_id();
        let target = FakeReloadTarget::new(&route_id, vec![root.join("tracked.jinja")]);
        let _guard = TemplateReloadRegistry::global().register(target.as_dyn());
        let provider_route = route_id.clone();
        let dev_provider = move || {
            template_kind_sources(
                TemplateReloadRegistry::global()
                    .route_watch_sources()
                    .into_iter()
                    .filter(|(route, _)| route.as_str() == provider_route.as_str())
                    .collect::<Vec<(String, Vec<PathBuf>)>>(),
            )
        };

        let discovery_count = Arc::new(AtomicUsize::new(0));
        let discovery_files = route_files.clone();
        let discover = {
            let discovery_count = Arc::clone(&discovery_count);
            move || {
                discovery_count.fetch_add(1, Ordering::SeqCst);
                for path in &discovery_files {
                    let _read = fs::read(path);
                }
                Ok(Vec::<RouteDefinition>::new())
            }
        };

        let pass_count = Arc::new(AtomicUsize::new(0));
        let publish = {
            let pass_count = Arc::clone(&pass_count);
            move |_rebuilt: &[String], _removed: &[String]| {
                pass_count.fetch_add(1, Ordering::SeqCst);
            }
        };

        let (shutdown, idle_rx, handle) =
            spawn_idle_watch_watcher(vec![root], discover, dev_provider, publish).await;

        // Drained gate: the acknowledgment is sent only once the queue is
        // observed empty and the pending-rescan flag is clear.
        // The first-ack wait is phase-labeled for CI diagnosis.
        // macOS CI load: FSEvents startup-wave settle / event round trip can exceed 5s; headroom is diagnostic, not measured; conditions unchanged
        wait_for_condition_named(
            "first-idle-ack after watcher start (quiet start)",
            || idle_rx.borrow().0 >= 1,
            Duration::from_secs(15),
        )
        .await;

        let (idle_seq_at_window_start, watermark_at_window_start) = *idle_rx.borrow();
        let pass_at_window_start = pass_count.load(Ordering::SeqCst);
        let discovery_at_window_start = discovery_count.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(2)).await; // allow-test-sleep: measurement window
        assert_eq!(
            idle_rx.borrow().0,
            idle_seq_at_window_start,
            "the idle sequence must stay fresh and unchanged across the quiet window"
        );
        assert_eq!(
            idle_rx.borrow().1,
            watermark_at_window_start,
            "the receive watermark must stay unchanged across the quiet window"
        );
        assert_eq!(
            pass_count.load(Ordering::SeqCst),
            pass_at_window_start,
            "quiet window must run zero reload passes"
        );
        assert_eq!(
            discovery_count.load(Ordering::SeqCst),
            discovery_at_window_start,
            "quiet window must run zero discovery passes"
        );

        stop_watcher(shutdown, handle).await;
    }

    /// 65 route folders, one edit must run exactly one pass.
    ///
    /// notify 8.2.1 FSEvents (`sinceWhen = kFSEventStreamEventIdSinceNow`,
    /// `latency = 0.0`, `FileEvents | NoDefer`) may surface pre-registration
    /// seed writes at stream start: per-file `Modify` flushes, `MustScanSubDirs`
    /// → `Flag::Rescan`, or 65-delivery overflow of the 64-slot queue driving
    /// recovery. Such a startup wave is bounded but may run one or more passes,
    /// so baselines are taken behind a payload-consistency warm-up fence: the
    /// warm-up edits the route's `DevTarget` source (`tracked.jinja`) and the
    /// witness is a post-snapshot commit whose captured payload
    /// (`FakeReloadTarget::commit_payloads`, read from `tracked_path` inside
    /// `commit()`) equals the complete warm-up body — content observed
    /// post-write, so a pre-write recovery commit (empty or other payload)
    /// cannot qualify, while a post-write recovery commit that observed the
    /// body is the accepted recovery-coverage case. The idle sequence is
    /// stored inside every commit before the payload is published (and before
    /// the `commits` increment), so observing a payload in the gate guarantees
    /// the cell already holds the committing epoch's sequence; the strict gate
    /// drains through that latest captured epoch (at or after the
    /// body-observing commit) by requiring a strictly newer idle ack —
    /// watermark-free because rescan notices bypass the queue. The drain covers
    /// prior queued/debouncing/recovery work, not future OS delivery; a later
    /// warm-up delivery moving only the idle sequence and watermark is the
    /// documented after-fence residual.
    /// Every wait names its phase, so a macOS CI timeout reports the exact gate.
    /// One logical edit is one write syscall (`overwrite_single_write`): no
    /// truncate-open Modify split on Linux inotify; the exact one-pass and
    /// one-discovery counts apply to the route edit, not the template warm-up
    /// (design.md §Fix); the 828 fence stays unchanged.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_edit_runs_exactly_one_pass_over_65_folders() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let root = tmp.path().to_path_buf();
        let route_files = seed_65_route_folders(&root);

        let (witness_tx, mut witness_rx) = tokio::sync::watch::channel((0u64, 0u64));
        let edit_idle_rx = witness_rx.clone();
        let commit_rx = witness_rx.clone();
        let warmup_seq_cell = Arc::new(AtomicU64::new(0));

        let tracked_path = root.join("tracked.jinja");
        // Pre-create the warm-up target so the dev-map key canonicalizes identically at registration and event time (normalize_path canonicalizes only existing paths; macOS /var vs /private/var, see design.md F3); delivery-class benefit is an unverified hypothesis.
        fs::write(&tracked_path, b"seed\n").expect("seed tracked.jinja");
        let warmup_body = "hello {{ 1 + 1 }}\n".repeat(4);
        let route_id = e2e_route_id();
        let target = FakeReloadTarget::new(&route_id, vec![tracked_path.clone()]);
        target.set_tracked_path(tracked_path.clone());
        target.set_commit_witness(Arc::clone(&warmup_seq_cell), commit_rx);
        let _guard = TemplateReloadRegistry::global().register(target.as_dyn());
        let provider_route = route_id.clone();
        let dev_provider = move || {
            template_kind_sources(
                TemplateReloadRegistry::global()
                    .route_watch_sources()
                    .into_iter()
                    .filter(|(route, _)| route.as_str() == provider_route.as_str())
                    .collect::<Vec<(String, Vec<PathBuf>)>>(),
            )
        };

        let edited_seen = Arc::new(AtomicBool::new(false));
        let edited_marker_seq = Arc::new(AtomicU64::new(0));
        let discovery_count = Arc::new(AtomicUsize::new(0));
        let discovery_files = route_files.clone();
        let discover = {
            let discovery_count = Arc::clone(&discovery_count);
            let edited_seen = Arc::clone(&edited_seen);
            let edited_marker_seq = Arc::clone(&edited_marker_seq);
            move || {
                discovery_count.fetch_add(1, Ordering::SeqCst);
                for path in &discovery_files {
                    let _read = fs::read(path);
                }
                let content = fs::read_to_string(&discovery_files[7]).unwrap_or_default();
                if content.contains("edited: true") {
                    edited_marker_seq.store(edit_idle_rx.borrow().0, Ordering::SeqCst);
                    edited_seen.store(true, Ordering::SeqCst);
                }
                Ok(Vec::<RouteDefinition>::new())
            }
        };

        let pass_count = Arc::new(AtomicUsize::new(0));
        let publish = {
            let pass_count = Arc::clone(&pass_count);
            move |_rebuilt: &[String], _removed: &[String]| {
                pass_count.fetch_add(1, Ordering::SeqCst);
            }
        };

        let (shutdown, handle) = spawn_idle_watch_watcher_with_idle_tx(
            vec![root],
            discover,
            dev_provider,
            publish,
            witness_tx,
        )
        .await;

        // Payload-consistency warm-up fence: a startup wave may run passes, so
        // baselines are taken only after a post-snapshot commit observed the
        // complete warm-up body and a strictly newer idle ack drains that epoch.
        // macOS CI load: FSEvents startup-wave settle / event round trip can exceed 5s; headroom is diagnostic, not measured; conditions unchanged
        wait_for_condition_named(
            "first-idle-ack after watcher start (startup-wave drain)",
            || witness_rx.borrow().0 >= 1,
            Duration::from_secs(15),
        )
        .await;
        let _idle_seq_after_first_ack = witness_rx.borrow().0;
        let commits_pre_warmup = target.commits.load(Ordering::SeqCst);

        overwrite_single_write(&tracked_path, warmup_body.as_bytes());
        // macOS CI load: FSEvents startup-wave settle / event round trip can exceed 5s; headroom is diagnostic, not measured; conditions unchanged
        wait_for_condition_named(
            "warm-up commit payload witness (tracked.jinja dev-target commit)",
            || {
                target
                    .commit_payloads
                    .lock()
                    .expect("commit payload log poisoned")
                    .iter()
                    .skip(commits_pre_warmup)
                    .any(|payload| payload == warmup_body.as_bytes())
            },
            Duration::from_secs(15),
        )
        .await;
        match tokio::time::timeout(
            Duration::from_secs(5),
            witness_rx.wait_for(|(s, _)| *s > warmup_seq_cell.load(Ordering::SeqCst)),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(_)) => panic!("idle channel closed before the warm-up drain ack"),
            Err(_) => panic!("no ack newer than the witnessed warm-up epoch within 5s"),
        }

        let (idle_baseline, watermark_baseline) = *witness_rx.borrow();
        let pass_baseline = pass_count.load(Ordering::SeqCst);
        let discovery_baseline = discovery_count.load(Ordering::SeqCst);

        tokio::time::sleep(Duration::from_secs(2)).await; // allow-test-sleep: measurement window
        assert_eq!(
            witness_rx.borrow().0,
            idle_baseline,
            "idle seq advanced in the post-drain window"
        );
        assert_eq!(
            witness_rx.borrow().1,
            watermark_baseline,
            "watermark advanced in the post-drain window"
        );
        assert_eq!(
            pass_count.load(Ordering::SeqCst),
            pass_baseline,
            "pass count moved in the post-drain window"
        );
        assert_eq!(
            discovery_count.load(Ordering::SeqCst),
            discovery_baseline,
            "discovery count moved in the post-drain window"
        );

        overwrite_single_write(&route_files[7], b"routes: []\nedited: true");
        // macOS CI load: FSEvents startup-wave settle / event round trip can exceed 5s; headroom is diagnostic, not measured; conditions unchanged
        wait_for_condition_named(
            "post-edit reload pass witness (pass_count > pass_baseline && edited_seen for route_files[7])",
            || {
                pass_count.load(Ordering::SeqCst) > pass_baseline
                    && edited_seen.load(Ordering::SeqCst)
            },
            Duration::from_secs(15),
        )
        .await;
        match tokio::time::timeout(
            Duration::from_secs(5),
            witness_rx.wait_for(|(seq, _)| *seq > edited_marker_seq.load(Ordering::SeqCst)),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(_)) => panic!("idle channel closed before the edit drain ack"),
            Err(_) => panic!("no ack newer than the witnessed edit epoch within 5s"),
        }
        assert_eq!(
            pass_count.load(Ordering::SeqCst),
            pass_baseline + 1,
            "one route-file edit must run exactly one pass"
        );
        assert_eq!(
            discovery_count.load(Ordering::SeqCst) - discovery_baseline,
            1,
            "one route-file edit must run discovery exactly once"
        );

        tokio::time::sleep(Duration::from_millis(500)).await; // allow-test-sleep: measurement window
        assert_eq!(
            pass_count.load(Ordering::SeqCst),
            pass_baseline + 1,
            "the pass counter must stay at baseline+1 across the observation window"
        );
        assert_eq!(
            discovery_count.load(Ordering::SeqCst) - discovery_baseline,
            1,
            "discovery must not run again in the observation window"
        );
        let (idle_seq_after, watermark_after) = *witness_rx.borrow();
        assert!(
            idle_seq_after > idle_baseline,
            "a second quiet period after the reload pass must advance the lifetime idle counter at least once"
        );
        assert!(
            watermark_after > watermark_baseline,
            "the edit's events must have been consumed (watermark {watermark_baseline} -> {watermark_after})"
        );

        stop_watcher(shutdown, handle).await;
    }

    // ── Task 1.2: recovery backoff ──────────────────────────────────────────

    /// Shared direct-drive scaffold for the recovery-backoff tests: a
    /// `CamelContext`, the standard `r1`/`/tmpl/a.html` dev map, a pass counter
    /// and timestamp recorder, a dispatch logger, the overflow flag/wake, and a
    /// cancellation token. Scenario-specific parts (reload pass, provider,
    /// dispatch) can be replaced on the harness before driving the loop.
    struct BackoffHarness {
        ctx: CamelContext,
        debounce: Duration,
        pass_count: Arc<AtomicUsize>,
        pass_timestamps: Arc<Mutex<Vec<tokio::time::Instant>>>,
        dispatched: Arc<Mutex<Vec<String>>>,
        flag: Arc<AtomicBool>,
        wake: Arc<Notify>,
        token: CancellationToken,
        provider: Box<dyn Fn() -> DevTargetMap + Send + Sync>,
        reload_pass: ReloadPass,
        dispatch: DispatchReload,
    }

    impl BackoffHarness {
        async fn new(debounce: Duration) -> Self {
            let ctx = CamelContext::builder()
                .build()
                .await
                .expect("context build");
            let dev_map = make_dev_map(&[("r1", &["/tmpl/a.html"])]);
            let pass_count = Arc::new(AtomicUsize::new(0));
            let pass_timestamps: Arc<Mutex<Vec<tokio::time::Instant>>> =
                Arc::new(Mutex::new(Vec::new()));
            let reload_pass: ReloadPass = {
                let pass_count = Arc::clone(&pass_count);
                let pass_timestamps = Arc::clone(&pass_timestamps);
                Box::new(move || {
                    let pass_count = Arc::clone(&pass_count);
                    let pass_timestamps = Arc::clone(&pass_timestamps);
                    Box::pin(async move {
                        pass_count.fetch_add(1, Ordering::SeqCst);
                        pass_timestamps
                            .lock()
                            .expect("pass times poisoned")
                            .push(tokio::time::Instant::now());
                        Ok(PassOutcome {
                            rebuilt: vec!["r1".to_string()],
                            removed: Vec::new(),
                            aborted: false,
                        })
                    })
                })
            };
            let dispatched = Arc::new(Mutex::new(Vec::new()));
            let token = CancellationToken::new();
            let dispatch = dispatch_logger(Arc::clone(&dispatched), token.clone());
            Self {
                ctx,
                debounce,
                pass_count,
                pass_timestamps,
                dispatched,
                flag: Arc::new(AtomicBool::new(false)),
                wake: Arc::new(Notify::new()),
                token,
                provider: Box::new(move || dev_map.clone()),
                reload_pass,
                dispatch,
            }
        }

        async fn loop_fut(
            &self,
            rx: mpsc::Receiver<notify::Result<Event>>,
        ) -> Result<(), CamelError> {
            let (parents_tx, _parents_rx) = watch::channel(Vec::new());
            run_reload_loop(
                rx,
                vec![PathBuf::from("routes")],
                self.ctx.runtime_execution_handle(),
                self.provider.as_ref(),
                self.reload_pass.as_ref(),
                &noop_publish,
                self.dispatch.as_ref(),
                parents_tx,
                Some(self.token.clone()),
                Arc::clone(&self.flag),
                Arc::clone(&self.wake),
                self.debounce,
                None,
            )
            .await
        }

        /// Fire arms 1..=5 sequentially: each below-threshold arm must complete
        /// its immediate recovery before the next arm fires.
        async fn fire_arms_one_to_five(&self) {
            for k in 1..=5usize {
                self.flag.store(true, Ordering::Release);
                self.wake.notify_one();
                settle().await;
                tokio::time::sleep(Duration::from_millis(1)).await; // allow-test-sleep: paused-clock advance
                settle().await;
                assert_eq!(
                    self.pass_count.load(Ordering::SeqCst),
                    k,
                    "arm {k} below the threshold must recover immediately"
                );
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn sustained_overflow_recoveries_are_backed_off_not_spinning() {
        let h = BackoffHarness::new(Duration::from_millis(20)).await;

        let (tx, rx) = mpsc::channel(8);
        let loop_fut = h.loop_fut(rx);
        let driver = async {
            settle().await;
            h.fire_arms_one_to_five().await;

            // Arm 6: first threshold arm — deferred by max(debounce 20 ms, floor 50 ms).
            let arm6_fire = tokio::time::Instant::now();
            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                5,
                "arm 6 must stay deferred at 20 ms; a non-deferred recovery would already be pass 6"
            );
            assert!(
                h.flag.load(Ordering::Acquire),
                "the pending-rescan flag must stay armed through the deferral"
            );
            tokio::time::sleep(Duration::from_millis(40)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                6,
                "arm 6 must run its deferred recovery past the 50 ms deadline"
            );
            let pass6_gap = {
                let times = h.pass_timestamps.lock().expect("pass times poisoned");
                times[5] - arm6_fire
            };
            assert!(
                pass6_gap >= Duration::from_millis(50) && pass6_gap <= Duration::from_millis(75),
                "pass 6 must run ~50 ms after arm 6 fired, got {pass6_gap:?}"
            );

            // Arms 7 and 8 are fresh threshold arms, fired only after the prior
            // pass completed: each proves its own deferral.
            for k in 7..=8usize {
                h.flag.store(true, Ordering::Release);
                h.wake.notify_one();
                settle().await;
                tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: paused-clock advance
                settle().await;
                assert_eq!(
                    h.pass_count.load(Ordering::SeqCst),
                    k - 1,
                    "fresh arm {k} must still be inside its own backoff at 20 ms"
                );
                tokio::time::sleep(Duration::from_millis(40)).await; // allow-test-sleep: paused-clock advance
                settle().await;
                assert_eq!(
                    h.pass_count.load(Ordering::SeqCst),
                    k,
                    "fresh arm {k} must complete its deferred recovery past the deadline"
                );
            }

            // Settlement with the channel open: no further recovery while the
            // channel stays connected and no new arm fires.
            tokio::time::sleep(Duration::from_millis(200)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                8,
                "recovery must stay settled at 8 passes while the channel remains open"
            );

            drop(tx);
            settle().await;
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
        assert_eq!(h.pass_count.load(Ordering::SeqCst), 8);
    }

    #[tokio::test(start_paused = true)]
    async fn backoff_warns_once_then_debug_and_deadline_does_not_restart() {
        use tracing::instrument::WithSubscriber;
        use tracing_subscriber::prelude::*;

        ensure_global_tracing_default();

        let h = BackoffHarness::new(Duration::from_millis(20)).await;

        let (_tx, rx) = mpsc::channel(8);
        let loop_fut = h.loop_fut(rx);

        let captured: Arc<Mutex<Vec<(tracing::Level, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let layer = BackoffCaptureLayer {
            events: Arc::clone(&captured),
        };
        let subscriber = tracing::Dispatch::new(tracing_subscriber::registry().with(layer));

        let driver = async {
            settle().await;
            h.fire_arms_one_to_five().await;

            // Arm 6: first threshold arm — WARN once at the deferral.
            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(h.pass_count.load(Ordering::SeqCst), 5);
            tokio::time::sleep(Duration::from_millis(40)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(h.pass_count.load(Ordering::SeqCst), 6);

            {
                let events = captured.lock().expect("tracing capture poisoned");
                let warns = backoff_recovery_messages(&events, tracing::Level::WARN);
                let debugs = backoff_recovery_messages(&events, tracing::Level::DEBUG);
                assert_eq!(
                    warns.len(),
                    1,
                    "the threshold deferral must WARN exactly once: {events:?}"
                );
                assert!(
                    warns[0].contains("threshold 5") && warns[0].contains("deferred"),
                    "the WARN must name the threshold and the deferral: {}",
                    warns[0]
                );
                assert!(
                    debugs.is_empty(),
                    "the first deferral must not emit a DEBUG hit: {events:?}"
                );
            }

            // Fresh arm 7: a later threshold hit logs DEBUG, not WARN.
            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                6,
                "fresh arm 7 must still be in its backoff at 20 ms"
            );
            tokio::time::sleep(Duration::from_millis(40)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(h.pass_count.load(Ordering::SeqCst), 7);
            {
                let events = captured.lock().expect("tracing capture poisoned");
                assert_eq!(
                    backoff_recovery_messages(&events, tracing::Level::WARN).len(),
                    1,
                    "subsequent threshold recoveries must not repeat the WARN: {events:?}"
                );
                assert!(
                    !backoff_recovery_messages(&events, tracing::Level::DEBUG).is_empty(),
                    "subsequent threshold recoveries must log DEBUG: {events:?}"
                );
            }

            // Arm 8: a notice during the backoff must not restart the deadline.
            let arm8_fire = tokio::time::Instant::now();
            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                7,
                "arm 8 must still be inside its backoff at 20 ms"
            );
            assert!(
                h.flag.load(Ordering::Acquire),
                "the flag must stay armed during arm 8's deferral"
            );
            // Mid-deferral notice: the flag is already armed; the stored wake
            // must not extend the fixed deadline.
            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            assert_eq!(h.pass_count.load(Ordering::SeqCst), 7);
            tokio::time::sleep(Duration::from_millis(40)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(h.pass_count.load(Ordering::SeqCst), 8);
            assert!(
                !h.flag.load(Ordering::Acquire),
                "the flag must be consumed only by the deferred recovery swap"
            );
            let pass8_gap = {
                let times = h.pass_timestamps.lock().expect("pass times poisoned");
                times[7] - arm8_fire
            };
            assert!(
                pass8_gap >= Duration::from_millis(50) && pass8_gap <= Duration::from_millis(51),
                "the mid-deferral notice must not extend the fixed 50 ms deadline, got {pass8_gap:?}"
            );

            h.token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver)
            .with_subscriber(subscriber)
            .await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
    }

    #[tokio::test(start_paused = true)]
    async fn backoff_uses_debounce_when_above_floor() {
        let h = BackoffHarness::new(Duration::from_millis(300)).await;

        let (tx, rx) = mpsc::channel(8);
        let loop_fut = h.loop_fut(rx);
        let driver = async {
            settle().await;
            // Arms 1..=5: each below-threshold arm recovers immediately; the
            // final arm skips the trailing advance so the pass 5 -> pass 6 gap
            // measures the 300 ms debounce alone.
            for k in 1..=5usize {
                h.flag.store(true, Ordering::Release);
                h.wake.notify_one();
                settle().await;
                assert_eq!(h.pass_count.load(Ordering::SeqCst), k);
                if k < 5 {
                    tokio::time::sleep(Duration::from_millis(1)).await; // allow-test-sleep: paused-clock advance
                    settle().await;
                }
            }

            // Arm 6: debounce 300 ms is above the 50 ms floor, so it IS the backoff.
            let arm6_fire = tokio::time::Instant::now();
            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                5,
                "arm 6 must still be backed off at 20 ms"
            );
            tokio::time::sleep(Duration::from_millis(290)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                6,
                "arm 6 must run after the 300 ms debounce backoff"
            );
            let gap = {
                let times = h.pass_timestamps.lock().expect("pass times poisoned");
                times[5] - times[4]
            };
            assert!(
                gap >= Duration::from_millis(300) && gap <= Duration::from_millis(305),
                "pass 5 -> pass 6 gap must equal the 300 ms debounce backoff, got {gap:?}"
            );
            let from_fire = {
                let times = h.pass_timestamps.lock().expect("pass times poisoned");
                times[5] - arm6_fire
            };
            assert!(
                from_fire >= Duration::from_millis(300) && from_fire <= Duration::from_millis(305),
                "deferred recovery must start 300 ms after arm 6 fired, got {from_fire:?}"
            );

            drop(tx);
            settle().await;
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
    }

    #[tokio::test(start_paused = true)]
    async fn backoff_resets_after_classified_batch_route_file() {
        let h = BackoffHarness::new(Duration::from_millis(20)).await;

        let (tx, rx) = mpsc::channel(8);
        let loop_fut = h.loop_fut(rx);
        let driver = async {
            settle().await;
            h.fire_arms_one_to_five().await;

            // Arm 6: deferred by the 50 ms floor.
            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(h.pass_count.load(Ordering::SeqCst), 5);
            tokio::time::sleep(Duration::from_millis(40)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(h.pass_count.load(Ordering::SeqCst), 6);

            // Classified RouteFile batch resets the consecutive count; its own
            // full pass consumes pass slot 7.
            tx.send(Ok(route_file_event("routes/a.yaml")))
                .await
                .expect("send classified route-file event");
            settle().await;
            tokio::time::sleep(Duration::from_millis(25)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                7,
                "the classified batch's own full pass must be pass 7"
            );

            // Overflow #7 after the classified batch: immediate recovery (no floor).
            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(1)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(h.pass_count.load(Ordering::SeqCst), 8);
            let gap = {
                let times = h.pass_timestamps.lock().expect("pass times poisoned");
                times[7] - times[6]
            };
            assert!(
                gap < Duration::from_millis(45),
                "classified RouteFile batch must reset the backoff count: pass 7 -> pass 8 gap was {gap:?}"
            );

            drop(tx);
            settle().await;
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
    }

    #[tokio::test(start_paused = true)]
    async fn backoff_resets_after_classified_batch_dev_target() {
        let mut h = BackoffHarness::new(Duration::from_millis(20)).await;
        let reg = fresh_registry();
        let target = FakeReloadTarget::new("r1", vec![PathBuf::from("/tmpl/a.html")]);
        let _guard = reg.register(target.as_dyn());
        h.provider = Box::new(move || {
            DevTargetMap::from_sources(&template_kind_sources(reg.route_watch_sources()))
        });
        h.reload_pass = {
            let pass_count = Arc::clone(&h.pass_count);
            let pass_timestamps = Arc::clone(&h.pass_timestamps);
            Box::new(move || {
                let pass_count = Arc::clone(&pass_count);
                let pass_timestamps = Arc::clone(&pass_timestamps);
                Box::pin(async move {
                    pass_count.fetch_add(1, Ordering::SeqCst);
                    pass_timestamps
                        .lock()
                        .expect("pass times poisoned")
                        .push(tokio::time::Instant::now());
                    Ok(PassOutcome {
                        rebuilt: Vec::new(),
                        removed: Vec::new(),
                        aborted: false,
                    })
                })
            })
        };
        let dispatch_calls = Arc::clone(&h.dispatched);
        let dispatch_log = Arc::clone(&h.dispatched);
        let shutdown = h.token.clone();
        let dispatch: DispatchReload = Box::new(move |route_id: &str| {
            let dispatch_log = Arc::clone(&dispatch_log);
            let route_id = route_id.to_string();
            let shutdown = shutdown.clone();
            Box::pin(async move {
                let bound = test_dispatch_bound(&route_id);
                bounded_dispatch(
                    async move {
                        dispatch_log
                            .lock()
                            .expect("dispatch log poisoned")
                            .push(route_id.clone());
                        reg.reload_route(&route_id).await
                    },
                    bound,
                    Some(&shutdown),
                )
                .await
            })
        });
        h.dispatch = dispatch;

        let (tx, rx) = mpsc::channel(8);
        let loop_fut = h.loop_fut(rx);
        let driver = async {
            settle().await;
            h.fire_arms_one_to_five().await;

            // Arm 6: deferred by the 50 ms floor.
            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(h.pass_count.load(Ordering::SeqCst), 5);
            tokio::time::sleep(Duration::from_millis(40)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(h.pass_count.load(Ordering::SeqCst), 6);

            let l = dispatch_calls.lock().expect("dispatch log poisoned").len();
            assert_eq!(
                l, 6,
                "recoveries 1..=6 must each have logged r1 in the dispatch log"
            );

            // Classified DevTarget batch: resets the consecutive count. The
            // simulated advance covers the 20 ms debounce window, so the
            // dispatch has completed at this checkpoint.
            tx.send(Ok(modify_event("/tmpl/a.html")))
                .await
                .expect("send classified dev-target event");
            settle().await;
            tokio::time::sleep(Duration::from_millis(25)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            let after_batch = dispatch_calls.lock().expect("dispatch log poisoned").len();
            assert!(
                after_batch > l,
                "classified DevTarget batch must dispatch past the recovery baseline: {l} -> {after_batch}"
            );
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                6,
                "a DevTarget batch must not run a full reload pass"
            );

            // Overflow #7 after the classified batch: immediate recovery.
            let arm7_fire = tokio::time::Instant::now();
            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(1)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                7,
                "overflow #7 after the classified DevTarget batch must recover immediately"
            );
            let gap = {
                let times = h.pass_timestamps.lock().expect("pass times poisoned");
                times[6] - arm7_fire
            };
            assert!(
                gap < Duration::from_millis(45),
                "classified DevTarget batch must reset the backoff count: recovery gap was {gap:?}"
            );

            drop(tx);
            settle().await;
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
    }

    #[tokio::test(start_paused = true)]
    async fn deferred_recovery_picks_up_edit_dropped_under_pressure() {
        let mut h = BackoffHarness::new(Duration::from_millis(20)).await;
        let tmp = tempfile::tempdir().expect("temp dir");
        let route_dir = tmp.path().join("routes");
        fs::create_dir_all(&route_dir).expect("create routes dir");
        let route_file = route_dir.join("a.yaml");
        fs::write(&route_file, "routes: []").expect("seed route file");
        let tracked = tmp.path().join("tmpl").join("a.html");
        fs::create_dir_all(tracked.parent().expect("tracked parent")).expect("create tmpl dir");
        fs::write(&tracked, "initial-template").expect("seed tracked template");

        let reg = fresh_registry();
        let target = FakeReloadTarget::new("r1", vec![tracked.clone()]);
        target.set_tracked_path(tracked.clone());
        let commits = Arc::clone(&target.commits);
        let target_for_dispatch = Arc::clone(&target);
        let _guard = reg.register(target.as_dyn());
        h.provider = Box::new(move || {
            DevTargetMap::from_sources(&template_kind_sources(reg.route_watch_sources()))
        });

        let route_reads: Arc<Mutex<Vec<(usize, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let pass_count = Arc::clone(&h.pass_count);
        h.reload_pass = {
            let route_reads = Arc::clone(&route_reads);
            let route_file = route_file.clone();
            Box::new(move || {
                let pass_count = Arc::clone(&pass_count);
                let route_reads = Arc::clone(&route_reads);
                let route_file = route_file.clone();
                Box::pin(async move {
                    let pass_index = pass_count.fetch_add(1, Ordering::SeqCst) + 1;
                    let content = fs::read_to_string(&route_file).unwrap_or_default();
                    route_reads
                        .lock()
                        .expect("route read log poisoned")
                        .push((pass_index, content));
                    Ok(PassOutcome {
                        rebuilt: Vec::new(),
                        removed: Vec::new(),
                        aborted: false,
                    })
                })
            })
        };

        let dispatched = Arc::clone(&h.dispatched);
        let shutdown = h.token.clone();
        let dispatch: DispatchReload = Box::new(move |route_id: &str| {
            let dispatched = Arc::clone(&dispatched);
            let route_id = route_id.to_string();
            let shutdown = shutdown.clone();
            let target = Arc::clone(&target_for_dispatch);
            Box::pin(async move {
                let bound = test_dispatch_bound(&route_id);
                bounded_dispatch(
                    async move {
                        dispatched
                            .lock()
                            .expect("dispatch log poisoned")
                            .push(route_id);
                        target.commit(Box::new(FakeStaged));
                        Ok(())
                    },
                    bound,
                    Some(&shutdown),
                )
                .await
            })
        });
        h.dispatch = dispatch;

        let (_tx, rx) = mpsc::channel(8);
        let loop_fut = h.loop_fut(rx);
        let driver =
            async {
                settle().await;

                for k in 1..=5usize {
                    h.flag.store(true, Ordering::Release);
                    h.wake.notify_one();
                    settle().await;
                    tokio::time::sleep(Duration::from_millis(1)).await; // allow-test-sleep: paused-clock advance
                    settle().await;
                    assert!(
                        commits.load(Ordering::SeqCst) >= k,
                        "arm {k} must have completed its own dispatch commit"
                    );
                }
                assert!(
                    h.pass_count.load(Ordering::SeqCst) >= 5,
                    "arms 1..=5 must have run at least five recovery passes"
                );
                assert!(
                    target
                        .commit_payloads
                        .lock()
                        .expect("commit payload log poisoned")
                        .iter()
                        .all(|payload| !String::from_utf8_lossy(payload)
                            .contains("dropped-edit-marker")),
                    "pre-edit commits cannot carry the dropped edit marker"
                );

                // Edits whose notifications are never delivered through the
                // channel: they are consumed as overflow arm 6.
                fs::write(&tracked, "dropped-edit-marker").expect("edit tracked template");
                fs::write(&route_file, "route-edit-marker").expect("edit route file");

                h.flag.store(true, Ordering::Release);
                h.wake.notify_one();
                settle().await;
                tokio::time::sleep(Duration::from_millis(20)).await; // allow-test-sleep: paused-clock advance
                settle().await;
                assert_eq!(
                    h.pass_count.load(Ordering::SeqCst),
                    5,
                    "arm 6 must still be deferred at 20 ms"
                );
                assert!(
                    target
                        .commit_payloads
                        .lock()
                        .expect("commit payload log poisoned")
                        .iter()
                        .all(|payload| !String::from_utf8_lossy(payload)
                            .contains("dropped-edit-marker")),
                    "no marker commit may happen before the deferred recovery"
                );
                assert!(
                    route_reads
                        .lock()
                        .expect("route read log poisoned")
                        .iter()
                        .all(|(_, content)| !content.contains("route-edit-marker")),
                    "no route-file read may see the dropped route edit before the deferred recovery"
                );

                tokio::time::sleep(Duration::from_millis(40)).await; // allow-test-sleep: paused-clock advance
                settle().await;
                assert_eq!(
                    h.pass_count.load(Ordering::SeqCst),
                    6,
                    "arm 6 must run the deferred recovery past the 50 ms deadline"
                );
                assert!(
                    target
                        .commit_payloads
                        .lock()
                        .expect("commit payload log poisoned")
                        .iter()
                        .any(|payload| String::from_utf8_lossy(payload)
                            .contains("dropped-edit-marker")),
                    "deferred recovery must commit the dropped template edit marker"
                );
                let reads = route_reads.lock().expect("route read log poisoned").clone();
                assert!(
                    reads.iter().any(|(pass_index, content)| *pass_index == 6
                        && content.contains("route-edit-marker")),
                    "deferred full pass must discover the dropped route-file edit: {reads:?}"
                );

                h.token.cancel();
            };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
    }

    #[tokio::test(start_paused = true)]
    async fn recovery_runs_after_in_flight_batch_settles() {
        let mut h = BackoffHarness::new(Duration::from_millis(20)).await;
        let reg = fresh_registry();
        let target = FakeReloadTarget::new("r1", vec![PathBuf::from("/tmpl/a.html")]);
        let _guard = reg.register(target.as_dyn());
        h.provider = Box::new(move || {
            DevTargetMap::from_sources(&template_kind_sources(reg.route_watch_sources()))
        });

        let pass_count = Arc::clone(&h.pass_count);
        h.reload_pass = {
            let pass_count = Arc::clone(&pass_count);
            Box::new(move || {
                let pass_count = Arc::clone(&pass_count);
                Box::pin(async move {
                    pass_count.fetch_add(1, Ordering::SeqCst);
                    Ok(PassOutcome {
                        rebuilt: Vec::new(),
                        removed: Vec::new(),
                        aborted: false,
                    })
                })
            })
        };

        let dispatch_log: Arc<Mutex<Vec<(String, usize)>>> = Arc::new(Mutex::new(Vec::new()));
        let shutdown = h.token.clone();
        let dispatch: DispatchReload = {
            let dispatch_log = Arc::clone(&dispatch_log);
            let shutdown = shutdown.clone();
            Box::new(move |route_id: &str| {
                let dispatch_log = Arc::clone(&dispatch_log);
                let pass_count = Arc::clone(&pass_count);
                let route_id = route_id.to_string();
                let shutdown = shutdown.clone();
                Box::pin(async move {
                    let bound = test_dispatch_bound(&route_id);
                    bounded_dispatch(
                        async move {
                            let at = pass_count.load(Ordering::SeqCst);
                            dispatch_log
                                .lock()
                                .expect("dispatch log poisoned")
                                .push((route_id, at));
                            Ok(())
                        },
                        bound,
                        Some(&shutdown),
                    )
                    .await
                })
            })
        };
        h.dispatch = dispatch;

        let (tx, rx) = mpsc::channel(8);
        let loop_fut = h.loop_fut(rx);
        let driver = async {
            settle().await;
            tx.send(Ok(route_file_event("routes/a.yaml")))
                .await
                .expect("send in-flight batch event");
            settle().await;
            tokio::time::sleep(Duration::from_millis(5)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                0,
                "the consumer must be parked in the debounce drain with no pass yet"
            );

            h.flag.store(true, Ordering::Release);
            h.wake.notify_one();
            settle().await;
            tokio::time::sleep(Duration::from_millis(15)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                2,
                "the batch's own pass and the subsequent recovery must both have run"
            );

            let entries = dispatch_log.lock().expect("dispatch log poisoned").clone();
            assert_eq!(
                entries,
                vec![("r1".to_string(), 2)],
                "recovery must dispatch after the batch pass (pass_count_at_dispatch == 2); preemption would sample 1"
            );

            tokio::time::sleep(Duration::from_millis(50)).await; // allow-test-sleep: paused-clock advance
            settle().await;
            assert_eq!(
                h.pass_count.load(Ordering::SeqCst),
                2,
                "a further bounded advance with the channel open must not run more passes"
            );
            h.token.cancel();
        };

        let (loop_result, ()) = futures::future::join(loop_fut, driver).await;
        assert!(loop_result.is_ok(), "loop must end with Ok(())");
    }
}
