//! Runtime state for the MCP Tasks extension (SEP-2663,
//! `io.modelcontextprotocol/tasks`).
//!
//! A listener whose config declares the optional `tasks` block advertises the
//! extension in `server/discover` (the capability builder in `server.rs`) and
//! keeps exactly one [`TasksState`] for the listener's lifetime. The state
//! encodes the design's lifecycle contract:
//!
//! - TTL: "The server may discard the task after the TTL elapses." The runner
//!   fails a task at the TTL deadline and the manager retains the terminal
//!   entry for one further window before eviction, so a client can still read
//!   the outcome.
//! - Live-task cap: "At the cap the server exercises its discretion ('MAY …
//!   at its own discretion') and serves the call synchronously — creation is
//!   never failed." [`TasksState::creation_gate`] serializes the cap check
//!   with the spawn so the cap is atomic under concurrent calls.
//! - Owner binding: "creation stores the route plan id, the authenticated
//!   principal tag (`format!("{provider_id}:{subject}")`; `None` for public
//!   routes), and whether the route plan resolved at creation, in the side
//!   map." That side map is [`TasksState::owners`], keyed by task id.
//!
//! The rmcp task store is deliberately kept behind this module: no rmcp type
//! leaves `src/adapter/` (ADR-0020).

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;

use camel_api::security_policy::AuthPrincipal as _;
use camel_auth::AuthenticatedPrincipal;
use rmcp::ErrorData;
use rmcp::model::CallToolResult;
use rmcp::task_manager::{TaskContext, TaskExit, TaskManager};
use tokio::sync::oneshot;

use super::server::KernelAuthn;
use super::server::kernel_authn_for;
use super::server::tool_result;
use crate::config::McpTasksConfig;
use crate::registry::McpBindSecurity;
use crate::types::McpToolResult;

/// Runtime state shared by every task-related request on one listener.
///
/// The task creation path (`call_tool`'s task branch) reads the manager,
/// allowlist, TTL, poll interval, cap, creation gate, and owner map; the task
/// methods (`tasks/get`, `tasks/update`, `tasks/cancel`) read the owner map
/// and the manager.
pub struct TasksState {
    /// rmcp's task store: id generation, lifecycle, TTL retention, and
    /// cooperative cancellation.
    pub(crate) manager: TaskManager,
    /// Tools eligible for task-backed dispatch: the config allowlist.
    pub(crate) allowed_tools: HashSet<String>,
    /// Task TTL from the config, used as the runner deadline plus one further
    /// retention window.
    pub(crate) ttl: Duration,
    /// Poll interval advertised to clients for task status.
    pub(crate) poll_interval: Duration,
    /// Maximum number of concurrently live tasks per server.
    pub(crate) max_live_tasks: usize,
    /// Serializes the cap check with the spawn so the live-task cap is atomic
    /// (design: at the cap the call is served synchronously, never failed).
    pub(crate) creation_gate: Mutex<()>,
    /// Per-task owner binding, keyed by task id. Never removed on a terminal
    /// transition: the task stays owner-readable through the retention window.
    pub(crate) owners: Mutex<HashMap<String, TaskOwner>>,
    /// Amortization watermark for [`drain_owners`].
    ///
    /// The drain runs on every `tasks/*` call and every creation, and its
    /// `retain` is O(owners) under both the owner lock and the manager's; the
    /// map grows at about the creation rate × 2·TTL. Keeping the watermark
    /// here (not under a second mutex) makes the fast path a plain atomic load
    /// next to the map it bounds: a drain is skipped while the map is below
    /// the watermark, and a drain that runs resets it to twice the retained
    /// size (never below `2 * max_live_tasks`), so at most one O(n) pass per
    /// doubling of the map.
    pub(crate) drain_watermark: AtomicUsize,
}

/// Owner binding for one created task (design: owner binding).
///
/// [`TasksState::owners`] keeps this so `tasks/get`, `tasks/update`, and
/// `tasks/cancel` can re-run kernel authentication against the plan that
/// created the task and require an owner match. Creation (`call_tool`'s task
/// branch) writes it; [`verify_owner`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOwner {
    /// Route plan id that created the task.
    pub(crate) route_id: String,
    /// `provider_id:subject` of the authenticated principal; `None` for a
    /// public route.
    pub(crate) principal_tag: Option<String>,
    /// Whether the route's plan resolved at creation. A planned task whose
    /// plan no longer resolves fails closed; a never-planned route keeps the
    /// kernel's normal `Public` answer.
    pub(crate) planned: bool,
}

impl TasksState {
    /// Build the state from one listener's `tasks` block.
    ///
    /// The config was validated at parse time (non-empty allowlist, non-zero
    /// TTL, poll interval, and cap), so this is a pure projection.
    pub(crate) fn new(config: &McpTasksConfig) -> Self {
        Self {
            manager: TaskManager::new(),
            allowed_tools: config.tools.iter().cloned().collect(),
            ttl: Duration::from_millis(config.ttl_ms),
            poll_interval: Duration::from_millis(config.poll_interval_ms),
            max_live_tasks: config.max_live_tasks,
            creation_gate: Mutex::new(()),
            owners: Mutex::new(HashMap::new()),
            drain_watermark: AtomicUsize::new(watermark_floor(config.max_live_tasks)),
        }
    }
}

/// `provider_id:subject` identity tag for a kernel principal.
///
/// The task creation path records it on the owner binding and the task
/// methods compare a fresh authentication outcome against it, so both sides
/// spell the tag exactly once, here.
pub(crate) fn principal_tag(principal: &AuthenticatedPrincipal) -> String {
    format!(
        "{}:{}",
        principal.provider_id(),
        principal.principal().subject
    )
}

/// The owner-safe answer for every task a caller may not observe: unknown,
/// evicted from the manager, or bound to another principal.
///
/// rmcp's own `tasks/*` unknown-task error uses this `-32602` shape, so a
/// foreign task is indistinguishable from a task that never existed.
fn unknown_task(task_id: &str) -> ErrorData {
    ErrorData::invalid_params(format!("unknown task: {task_id}"), None)
}

/// Whether a fresh kernel outcome matches the binding recorded at creation.
///
/// A public creation (`principal_tag: None`) matches only `Public`; a bound
/// creation matches only a granted principal whose tag equals the record. A
/// denial, or the other combination, never matches.
fn owner_matches(owner: &TaskOwner, authn: &KernelAuthn) -> bool {
    match (&owner.principal_tag, authn) {
        (None, KernelAuthn::Public) => true,
        (Some(tag), KernelAuthn::Granted(principal)) => principal_tag(principal) == *tag,
        _ => false,
    }
}

/// The lowest watermark [`drain_owners`] may set: twice the live-task cap, so
/// a listener whose tasks settle always tolerates at least one cap's worth of
/// stale bindings before paying for a pass. Saturating so an absurd configured
/// cap cannot wrap.
fn watermark_floor(max_live_tasks: usize) -> usize {
    max_live_tasks.saturating_mul(2).max(2)
}

/// Drop owner bindings whose task the manager no longer holds (TTL eviction).
///
/// The owner map is bounded by the manager's retention window: every
/// `tasks/*` call runs this first, so an evicted task's binding cannot
/// accumulate for the listener's lifetime.
///
/// The retain is O(owners) under both this map's lock and the manager's, and
/// it runs on every `tasks/*` call and every creation. The watermark makes
/// that cost amortized: below it the drain returns without a single manager
/// lookup, and a drain that runs resets the watermark to twice the retained
/// size (never below [`watermark_floor`]) — so the map at most doubles between
/// O(n) passes and remains bounded by the manager's retention window.
pub(crate) fn drain_owners(state: &TasksState) {
    let mut owners = state
        .owners
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if owners.len() < state.drain_watermark.load(Ordering::Relaxed) {
        return;
    }
    owners.retain(|task_id, _| state.manager.get_task(task_id).is_ok());
    state.drain_watermark.store(
        watermark_floor(state.max_live_tasks).max(owners.len().saturating_mul(2)),
        Ordering::Relaxed,
    );
}

/// Verify the calling principal against a task's owner binding.
///
/// A task the owner map does not know answers as unknown. A planned task
/// whose route plan no longer resolves fails closed with the same answer: the
/// plan can no longer authenticate the caller, so the task is no longer
/// observable. Otherwise the kernel re-authenticates the caller against the
/// SAME resolved plan and the outcome must match the record
/// ([`owner_matches`]). A route with no plan (never planned at creation)
/// keeps the kernel's normal `Public` answer.
///
/// The plan is resolved exactly once. A second lookup could observe a plan
/// that vanished after the fail-closed check and authenticate the caller as
/// `Public`, so the record and the authentication must share one snapshot.
///
/// Every failure answers the same `-32602` shape, so a caller cannot learn
/// whether a task exists, was evicted, or belongs to someone else.
pub(crate) async fn verify_owner(
    state: &TasksState,
    security: &McpBindSecurity,
    task_id: &str,
    headers: &http::HeaderMap,
) -> Result<(), ErrorData> {
    // Clone the record out before the await: the std `MutexGuard` must not be
    // held across the kernel authentication call.
    let owner = state
        .owners
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(task_id)
        .cloned();
    let Some(owner) = owner else {
        return Err(unknown_task(task_id));
    };
    let plan = security.plan_for(&owner.route_id);
    if owner.planned && plan.is_none() {
        return Err(unknown_task(task_id));
    }
    let authn = match plan {
        Some(plan) => kernel_authn_for(security, &owner.route_id, &plan, headers).await,
        None => KernelAuthn::Public,
    };
    if owner_matches(&owner, &authn) {
        Ok(())
    } else {
        Err(unknown_task(task_id))
    }
}

/// Which of the runner's three control events fired first.
enum RunnerEvent {
    /// The route answered, or dropped its one-shot reply channel.
    Reply(Result<McpToolResult, oneshot::error::RecvError>),
    /// `tasks/cancel` was received for this task.
    Cancelled,
    /// The task TTL elapsed before the route answered.
    TtlElapsed,
}

/// One task-mode tool dispatch: await the route's one-shot reply, the task's
/// cancellation, or the TTL deadline — whichever comes first.
///
/// The select is `biased` with the reply arm first, so a reply the route has
/// already delivered wins over a simultaneous cancel or TTL expiry: the work
/// finished before the control event arrived, and the caller gets its result.
///
/// Every exit path drops the reply receiver before mapping the outcome. That
/// drop is the dispatch-release seam: the bridge observes
/// `invocation.reply.closed()` in its `send_and_wait` and abandons the
/// in-flight dispatch, whose existing cancel token stops the route at its next
/// step boundary (spec: cancellation and TTL expiry both release the dispatch;
/// no second cancellation mechanism, no dispatch timeout in task mode — the
/// TTL replaces it).
pub(crate) async fn run_tool_task(
    ctx: TaskContext,
    mut reply_rx: oneshot::Receiver<McpToolResult>,
    ttl: Duration,
    name: String,
) -> Result<CallToolResult, TaskExit> {
    tracing::debug!(
        task = %ctx.task_id(),
        tool = %name,
        ttl_ms = ttl.as_millis(),
        "MCP task dispatch started"
    );
    let event = tokio::select! {
        biased;
        reply = &mut reply_rx => RunnerEvent::Reply(reply),
        _ = ctx.cancelled() => RunnerEvent::Cancelled,
        _ = tokio::time::sleep(ttl) => RunnerEvent::TtlElapsed,
    };
    // Release the dispatch before reporting the outcome: on the cancel and
    // TTL arms the route may still be holding the invocation.
    drop(reply_rx);
    match event {
        // Exactly the synchronous projection: the bridge's `is_error` flag
        // alone decides error vs success.
        RunnerEvent::Reply(Ok(reply)) => Ok(tool_result(reply)),
        RunnerEvent::Reply(Err(_)) => Err(TaskExit::Error(ErrorData::internal_error(
            "route dropped its reply",
            None,
        ))),
        RunnerEvent::Cancelled => Err(TaskExit::Cancelled),
        RunnerEvent::TtlElapsed => Err(TaskExit::Error(ErrorData::internal_error(
            "task ttl elapsed",
            None,
        ))),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::adapter::server::{McpServerAdapter, handle_cancel_task, handle_get_task};
    use camel_api::CamelError;
    use camel_api::security_policy::{
        AccessMode, CredentialSource, Principal, RouteSecurityPlan, TransportId,
    };
    use camel_auth::{ProviderEntry, ProviderRegistry, TokenAuthenticator};
    use rmcp::model::{
        CancelTaskParams, DetailedTask, ErrorCode, GetTaskParams, TaskPayload, TaskStatus,
    };
    use rmcp::task_manager::TaskOptions;

    /// Task TTL used by the runner tests that drive the reply/cancel arms: a
    /// value far beyond anything the paused clock reaches, so the TTL arm
    /// cannot win by accident.
    const TEST_TTL_MS: u64 = 60_000;

    /// Suggested poll interval stamped on the spawned test tasks.
    const TEST_POLL_INTERVAL_MS: u64 = 10;

    /// Runner deadline for the TTL test: 1 ms on the paused clock, so the
    /// explicit advance fires the runner's TTL arm. The task's own
    /// `TaskOptions` TTL stays long, so rmcp's real-time sweep cannot evict or
    /// fail the task underneath the runner.
    const TEST_RUNNER_TTL_MS: u64 = 1;

    /// Bound on awaiting the runner's reply-receiver drop. The drop is
    /// deterministic (the runner drops `reply_rx` on every exit path), so the
    /// bound only turns a hang into a failure.
    const TEST_CLOSED_TIMEOUT: Duration = Duration::from_secs(5);

    fn task_options(ttl_ms: u64) -> TaskOptions {
        TaskOptions::new()
            .with_ttl_ms(ttl_ms)
            .with_poll_interval_ms(TEST_POLL_INTERVAL_MS)
    }

    /// Yield until the spawned operation reaches a terminal state (the
    /// manager records it after the operation future resolves).
    async fn settle(manager: &TaskManager, task_id: &str) -> DetailedTask {
        for _ in 0..100 {
            let detailed = manager.get_task(task_id).expect("task must be observable");
            if detailed.status().is_terminal() {
                return detailed;
            }
            tokio::task::yield_now().await;
        }
        panic!("task {task_id} did not settle after 100 scheduler yields");
    }

    #[tokio::test(start_paused = true)]
    async fn runner_completes_with_route_reply() {
        let manager = TaskManager::new();
        let (reply_tx, reply_rx) = oneshot::channel();
        let task = manager.spawn(task_options(TEST_TTL_MS), move |ctx| {
            Box::pin(run_tool_task(
                ctx,
                reply_rx,
                Duration::from_millis(TEST_TTL_MS),
                "echo".to_owned(),
            ))
        });

        reply_tx
            .send(McpToolResult {
                content: serde_json::json!("done"),
                is_error: false,
            })
            .expect("route reply must reach the runner");

        let detailed = settle(&manager, &task.task_id).await;
        assert_eq!(detailed.status(), TaskStatus::Completed);
        let result = match detailed.payload {
            TaskPayload::Completed { result } => result,
            other => panic!("a route reply must complete the task, got {other:?}"),
        };
        assert_eq!(
            result["content"][0]["text"],
            serde_json::json!("done"),
            "the task result must carry the route's content"
        );
        assert_eq!(
            result["isError"],
            serde_json::json!(false),
            "a non-error reply completes as a successful tool result"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn runner_cancel_drops_reply_receiver() {
        let manager = TaskManager::new();
        let (mut reply_tx, reply_rx) = oneshot::channel::<McpToolResult>();
        let task = manager.spawn(task_options(TEST_TTL_MS), move |ctx| {
            Box::pin(run_tool_task(
                ctx,
                reply_rx,
                Duration::from_millis(TEST_TTL_MS),
                "slow".to_owned(),
            ))
        });

        manager
            .cancel_task(&task.task_id)
            .expect("cancel must be acknowledged");

        // The receiver drop is the dispatch release: prove it happened before
        // polling, so a terminal status cannot mask a still-open channel.
        tokio::time::timeout(TEST_CLOSED_TIMEOUT, reply_tx.closed())
            .await
            .expect("the runner must drop the reply receiver when cancelled");

        let detailed = settle(&manager, &task.task_id).await;
        assert_eq!(detailed.status(), TaskStatus::Cancelled);
        assert!(
            reply_tx.is_closed(),
            "the runner must drop the reply receiver to release the dispatch"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn runner_ttl_fails_task() {
        // The task's own TTL must outlive the test: rmcp sweeps TTL on real
        // time, so a 1 ms task TTL would race the paused runner clock. The
        // short deadline is the runner's alone, passed to `run_tool_task`.
        let state = TasksState::new(&McpTasksConfig {
            tools: vec!["slow".to_owned()],
            ttl_ms: TEST_TTL_MS,
            poll_interval_ms: TEST_POLL_INTERVAL_MS,
            max_live_tasks: 4,
        });
        let (mut reply_tx, reply_rx) = oneshot::channel::<McpToolResult>();
        let task = state.manager.spawn(task_options(TEST_TTL_MS), move |ctx| {
            Box::pin(run_tool_task(
                ctx,
                reply_rx,
                Duration::from_millis(TEST_RUNNER_TTL_MS),
                "slow".to_owned(),
            ))
        });
        assert!(
            !reply_tx.is_closed(),
            "the route's reply must still be awaited before the TTL"
        );

        // Let the spawned runner poll once and register its TTL timer before
        // the virtual clock moves: a timer created after the advance would
        // start at the advanced instant and never fire.
        for _ in 0..3 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_millis(TEST_RUNNER_TTL_MS)).await;

        // The drop releases the dispatch; await it before polling so the
        // assertion cannot be satisfied by SDK-side expiry instead.
        tokio::time::timeout(TEST_CLOSED_TIMEOUT, reply_tx.closed())
            .await
            .expect("the runner must drop the reply receiver at the TTL deadline");

        let detailed = settle(&state.manager, &task.task_id).await;
        assert_eq!(detailed.status(), TaskStatus::Failed);
        let error = match detailed.payload {
            TaskPayload::Failed { error } => error,
            other => panic!("ttl expiry must fail the task, got {other:?}"),
        };
        assert_eq!(
            error.get("code").and_then(serde_json::Value::as_i64),
            Some(-32603),
            "ttl expiry fails the task with the internal-error code"
        );
        assert!(
            error
                .get("message")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|message| message.contains("task ttl elapsed")),
            "the failure must be the runner's TTL outcome, got {error:?}"
        );
        assert!(
            reply_tx.is_closed(),
            "ttl expiry must release the dispatch through the reply receiver"
        );
    }

    // ── Owner binding (Task 1.4) ──────────────────────────────────────────

    /// Provider id every owner-binding test mints principals under.
    const TEST_PROVIDER_ID: &str = "prov";

    /// A stub authenticator: `alice-token`/`bob-token` mint the matching
    /// subject under [`TEST_PROVIDER_ID`]; anything else is denied.
    struct TestAuthenticator;

    #[async_trait::async_trait]
    impl TokenAuthenticator for TestAuthenticator {
        async fn authenticate_bearer(&self, token: &str) -> Result<Principal, CamelError> {
            match token {
                "alice-token" => Ok(test_principal("alice")),
                "bob-token" => Ok(test_principal("bob")),
                _ => Err(CamelError::Unauthenticated("invalid credential".into())),
            }
        }
    }

    fn test_principal(subject: &str) -> Principal {
        Principal {
            subject: subject.to_owned(),
            issuer: "native".to_owned(),
            audience: Vec::new(),
            scopes: Vec::new(),
            roles: Vec::new(),
            claims: serde_json::Value::Null,
        }
    }

    fn tasks_config() -> McpTasksConfig {
        McpTasksConfig {
            tools: vec!["echo".to_owned()],
            ttl_ms: TEST_TTL_MS,
            poll_interval_ms: TEST_POLL_INTERVAL_MS,
            max_live_tasks: 4,
        }
    }

    /// A security book whose provider mints `alice`/`bob` from bearer
    /// tokens, with `route_id` protected by an `Authenticated` plan.
    ///
    /// The returned owner token must stay alive for the test: the registered
    /// plan is dead (and pruned) once it drops.
    fn protected_security(route_id: &str) -> (Arc<McpBindSecurity>, Arc<()>) {
        let providers = Arc::new(ProviderRegistry::new());
        providers.register(
            TEST_PROVIDER_ID,
            ProviderEntry {
                authenticator: Arc::new(TestAuthenticator),
                audience_binding: None,
            },
        );
        let security = Arc::new(McpBindSecurity::new());
        let owner = Arc::new(());
        security.register_plan(
            route_id,
            RouteSecurityPlan {
                access_mode: AccessMode::Authenticated,
                provider_ref: Some(TEST_PROVIDER_ID.to_owned()),
                transport: TransportId::Mcp,
                credential_sources: vec![CredentialSource::AuthorizationHeader],
                audience_binding: None,
            },
            Some(providers),
            Arc::downgrade(&owner),
        );
        (security, owner)
    }

    fn bearer(token: &str) -> http::HeaderMap {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            "authorization",
            format!("Bearer {token}") // allow-secret: test fixture header, not a credential
                .parse()
                .expect("valid authorization header value"),
        );
        headers
    }

    fn insert_owner(state: &TasksState, task_id: &str, owner: TaskOwner) {
        state
            .owners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(task_id.to_owned(), owner);
    }

    /// Every owner rejection answers the same rmcp unknown-task shape.
    fn assert_unknown_task(result: Result<(), ErrorData>) {
        let error = result.expect_err("a foreign or vanished task must answer as unknown");
        assert_eq!(
            error.code,
            ErrorCode::INVALID_PARAMS,
            "unknown-task answers -32602 invalid params"
        );
        assert!(
            error.message.contains("unknown task"),
            "the answer must use rmcp's unknown-task shape, got {}",
            error.message
        );
    }

    #[tokio::test]
    async fn owner_mismatch_answers_unknown_task() {
        let state = TasksState::new(&tasks_config());
        let (security, _owner) = protected_security("route-protected");
        insert_owner(
            &state,
            "task-1",
            TaskOwner {
                route_id: "route-protected".to_owned(),
                principal_tag: Some(format!("{TEST_PROVIDER_ID}:alice")),
                planned: true,
            },
        );

        // Authenticates successfully as `bob`, but the task belongs to
        // `alice`: a granted-but-foreign principal is an unknown task.
        assert_unknown_task(verify_owner(&state, &security, "task-1", &bearer("bob-token")).await);
    }

    #[tokio::test]
    async fn planned_vanished_fails_closed() {
        let state = TasksState::new(&tasks_config());
        let security = Arc::new(McpBindSecurity::new());
        // The record is deliberately public-shaped: with the plan gone,
        // `kernel_authn` would answer `Public` and match. Only the
        // planned-then-vanished branch can reject this caller, so the test
        // isolates that branch.
        insert_owner(
            &state,
            "task-1",
            TaskOwner {
                route_id: "route-gone".to_owned(),
                principal_tag: None,
                planned: true,
            },
        );

        assert_unknown_task(
            verify_owner(&state, &security, "task-1", &http::HeaderMap::new()).await,
        );
    }

    #[tokio::test]
    async fn never_planned_public_route_matches_public_only() {
        let state = TasksState::new(&tasks_config());
        let security = Arc::new(McpBindSecurity::new());
        insert_owner(
            &state,
            "task-public",
            TaskOwner {
                route_id: "route-public".to_owned(),
                principal_tag: None,
                planned: false,
            },
        );
        verify_owner(&state, &security, "task-public", &http::HeaderMap::new())
            .await
            .expect("a public caller re-authenticates as Public on a plan-less route");

        // The same never-planned binding on a route that later became
        // protected: a granted principal is not the recorded public identity.
        let (later_protected, _owner) = protected_security("route-later-protected");
        insert_owner(
            &state,
            "task-later",
            TaskOwner {
                route_id: "route-later-protected".to_owned(),
                principal_tag: None,
                planned: false,
            },
        );
        assert_unknown_task(
            verify_owner(
                &state,
                &later_protected,
                "task-later",
                &bearer("alice-token"),
            )
            .await,
        );
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_on_terminal_leaves_status() {
        // Drives the adapter's own `tasks/cancel` handler (not the manager
        // directly), so a regression that dropped the owner entry or skipped
        // the ack on this path would fail here.
        let state = Arc::new(TasksState::new(&tasks_config()));
        let security = Arc::new(McpBindSecurity::new());
        let adapter =
            McpServerAdapter::test_fixture(Arc::clone(&security), Some(Arc::clone(&state)));
        let (reply_tx, reply_rx) = oneshot::channel();
        let task = state.manager.spawn(task_options(TEST_TTL_MS), move |ctx| {
            Box::pin(run_tool_task(
                ctx,
                reply_rx,
                Duration::from_millis(TEST_TTL_MS),
                "echo".to_owned(),
            ))
        });
        insert_owner(
            &state,
            &task.task_id,
            TaskOwner {
                route_id: "route-public".to_owned(),
                principal_tag: None,
                planned: false,
            },
        );
        reply_tx
            .send(McpToolResult {
                content: serde_json::json!("done"),
                is_error: false,
            })
            .expect("route reply must reach the runner");
        settle(&state.manager, &task.task_id).await;

        handle_cancel_task(
            &adapter,
            CancelTaskParams::new(task.task_id.clone()),
            &http::HeaderMap::new(),
        )
        .await
        .expect("cancel on a terminal task acknowledges through the adapter");

        let result = handle_get_task(
            &adapter,
            GetTaskParams::new(task.task_id.clone()),
            &http::HeaderMap::new(),
        )
        .await
        .expect("the owner must still read its settled task through the adapter");
        assert_eq!(
            result.task.status(),
            TaskStatus::Completed,
            "cancel must not rewrite a terminal status"
        );
        let owners = state
            .owners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(
            owners.contains_key(&task.task_id),
            "the owner binding survives the terminal transition"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn owner_map_drains_evicted_entries() {
        let state = TasksState::new(&tasks_config());
        let (live_reply, live_rx) = oneshot::channel::<McpToolResult>();
        let live = state.manager.spawn(task_options(TEST_TTL_MS), move |ctx| {
            Box::pin(run_tool_task(
                ctx,
                live_rx,
                Duration::from_millis(TEST_TTL_MS),
                "slow".to_owned(),
            ))
        });
        // Zero TTL: the next sweep marks the entry failed and evicts it in the
        // same pass, so the manager no longer holds it.
        let (evicted_reply, evicted_rx) = oneshot::channel::<McpToolResult>();
        let evicted = state.manager.spawn(
            TaskOptions::new()
                .with_ttl_ms(0_u64)
                .with_poll_interval_ms(TEST_POLL_INTERVAL_MS),
            move |ctx| {
                Box::pin(run_tool_task(
                    ctx,
                    evicted_rx,
                    Duration::from_millis(TEST_TTL_MS),
                    "evicted".to_owned(),
                ))
            },
        );
        for (task_id, route_id) in [
            (&live.task_id, "route-live"),
            (&evicted.task_id, "route-evicted"),
        ] {
            insert_owner(
                &state,
                task_id,
                TaskOwner {
                    route_id: route_id.to_owned(),
                    principal_tag: None,
                    planned: false,
                },
            );
        }
        // Keep both reply senders alive: neither runner may settle by a
        // dropped reply before the drain runs.
        let _reply_senders = (live_reply, evicted_reply);
        // Two bindings are below the two-bindings-per-cap watermark, so lower
        // it to the map's size: the test drives the drain pass itself.
        state
            .drain_watermark
            .store(2, std::sync::atomic::Ordering::Relaxed);

        drain_owners(&state);

        let owners = state
            .owners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(
            owners.contains_key(&live.task_id),
            "a live task's owner binding must survive the drain"
        );
        assert!(
            !owners.contains_key(&evicted.task_id),
            "an evicted task's owner binding must be drained"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn drain_is_amortized_by_watermark() {
        // A one-task cap puts the watermark at its floor: 2.
        let state = TasksState::new(&McpTasksConfig {
            tools: vec!["echo".to_owned()],
            ttl_ms: TEST_TTL_MS,
            poll_interval_ms: TEST_POLL_INTERVAL_MS,
            max_live_tasks: 1,
        });
        assert_eq!(
            state
                .drain_watermark
                .load(std::sync::atomic::Ordering::Relaxed),
            2,
            "the watermark starts at twice the live-task cap"
        );

        // Below the watermark: a binding the manager no longer holds survives
        // the drain, which proves no manager lookup ran at all.
        insert_owner(
            &state,
            "stale-below",
            TaskOwner {
                route_id: "route-stale".to_owned(),
                principal_tag: None,
                planned: false,
            },
        );
        drain_owners(&state);
        assert!(
            state
                .owners
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains_key("stale-below"),
            "a below-watermark drain must not consult the manager"
        );

        // Two live tasks bring the map to the watermark; one more stale entry
        // rides along to be dropped by the pass itself.
        let mut live_replies = Vec::new();
        for index in 0..2 {
            let (reply_tx, reply_rx) = oneshot::channel::<McpToolResult>();
            let task = state.manager.spawn(task_options(TEST_TTL_MS), move |ctx| {
                Box::pin(run_tool_task(
                    ctx,
                    reply_rx,
                    Duration::from_millis(TEST_TTL_MS),
                    format!("live-{index}"),
                ))
            });
            insert_owner(
                &state,
                &task.task_id,
                TaskOwner {
                    route_id: "route-live".to_owned(),
                    principal_tag: None,
                    planned: false,
                },
            );
            live_replies.push(reply_tx);
        }
        insert_owner(
            &state,
            "stale-at-watermark",
            TaskOwner {
                route_id: "route-stale".to_owned(),
                principal_tag: None,
                planned: false,
            },
        );
        assert_eq!(
            state
                .owners
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .len(),
            4,
            "the test must bring the map to the watermark"
        );

        drain_owners(&state);

        let owners = state
            .owners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(
            !owners.contains_key("stale-below") && !owners.contains_key("stale-at-watermark"),
            "a drain at the watermark must drop every binding the manager lost"
        );
        assert_eq!(owners.len(), 2, "both live bindings must survive the drain");
        drop(owners);
        assert_eq!(
            state
                .drain_watermark
                .load(std::sync::atomic::Ordering::Relaxed),
            4,
            "a drain resets the watermark to twice the retained size"
        );
        // Keep both runners' reply senders alive: neither task may settle
        // before the assertions above.
        drop(live_replies);
    }
}
