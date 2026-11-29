//! MCP server-role Consumer — bridges registry-dispatched tool invocations
//! and resource reads into the route's Pipeline (Task 2.4; kernel
//! migration Task 2.6).
//!
//! Follows the repo's request-reply bridge consumers (`MqttConsumer` in
//! `camel-mqtt`, `KafkaConsumer` in `camel-kafka`, `SqlConsumer` in
//! `camel-sql`, `SurrealDbConsumer` in `camel-component-surrealdb`): the
//! shared Streamable-HTTP listener comes from the process-global
//! [`McpServerRegistry`] (one per bind, ADR-0060), this consumer registers
//! its route channel in the listener's tool or resource registry, and a
//! spawned bridge task turns each [`McpToolInvocation`] /
//! [`McpResourceRead`] into an Exchange that is handed to the route through
//! [`ConsumerContext::send_and_wait`] — the same request-reply handoff those
//! consumers use, with the route's answer sent back on the invocation's
//! oneshot `reply`.
//!
//! Security (Task 2.6): the route controller wires the compiled
//! [`RouteSecurityPlan`] and provider snapshot through
//! [`Consumer::set_security_context`] before `start()`; start registers
//! them with the bind's dispatch-security book (keyed by route id) and runs
//! the ADR-0061 per-bind exposure gate. The rmcp adapter then authenticates
//! each invocation at the request seam (`kernel_authenticate`) and the
//! bridge installs the minted principal as the Exchange's typed carrier
//! before the pipeline runs.
//!
//! Lifecycle: `start()` resolves the named server's config (fail-fast on an
//! unknown server or a bind-policy violation), spawns the shared listener if
//! needed, registers, spawns the bridge, and signals readiness (Explicit
//! startup mode). `stop()` unregisters and releases the handle; subsequent
//! dispatch resolves `None` and maps to a clean MCP method error instead of
//! awaiting a dead channel.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use camel_api::security_policy::{AccessMode, RouteSecurityPlan, TransportId};
use camel_api::{Body, CamelError, Exchange, Message};
use camel_auth::install_carrier;
use camel_component_api::{
    ConcurrencyModel, Consumer, ConsumerContext, ConsumerStartupMode, SecurityContext,
};

use crate::config::{McpDeclaredServer, McpServerConfig, validate_server_policy};
use crate::endpoint::McpEndpointUri;
use crate::error::McpError;
use crate::registry::{McpListenerHandle, McpServerRegistry};
use crate::types::{McpResource, McpResourceRead, McpToolInvocation, McpToolResult, ToolMetadata};

/// Buffer for registry → bridge invocations (feeds the request-reply
/// `send_and_wait` bridge that `MqttConsumer` / `KafkaConsumer` /
/// `SqlConsumer` / `SurrealDbConsumer` also run).
const INVOCATION_BUFFER: usize = 64;

/// Upper bound when materializing a streamed route output body.
const MAX_STREAM_BODY_BYTES: usize = 10 << 20;

/// Merge the DSL-declared listener values into the TOML server config
/// (spec: MCP listener ownership).
///
/// The DSL `mcp:` block owns `bind`/`tls`/`max_tools`/`max_resources` when
/// it declares them — they ARE the runtime values for listener
/// construction/lookup. TOML `mcp.servers.<name>` remains the source for
/// keys with no DSL counterpart (`allowed_hosts`, `security_policy`,
/// `dispatch_timeout_secs`) and those still apply untouched.
///
/// Conflict rule: a key DECLARED by both sides with different values fails
/// start with [`McpError::ConfigConflict`] naming both sources and both
/// values. Caps and TLS are presence-based (`Option` on both sides): a
/// value declared by exactly one side is that side's runtime value —
/// silence on the other side is not a disagreement — and a cap declared by
/// neither keeps the 128 default (`config::DEFAULT_CAP`), applied after
/// this merge at listener materialization so the default can never
/// conflict with or overwrite a declared value. `bind` is always declared
/// by both sides and compared directly.
fn merge_declared_server(
    server: &str,
    mut toml: McpServerConfig,
    dsl: &McpDeclaredServer,
) -> Result<McpServerConfig, McpError> {
    if toml.bind != dsl.bind {
        return Err(McpError::ConfigConflict {
            server: server.to_string(),
            key: "bind",
            dsl: dsl.bind.clone(),
            toml: toml.bind.clone(),
        });
    }
    match (&dsl.tls, &toml.tls) {
        // Both sides declared TLS with different paths — hard conflict.
        (Some(dsl_tls), Some(toml_tls)) if dsl_tls != toml_tls => {
            return Err(McpError::ConfigConflict {
                server: server.to_string(),
                key: "tls",
                dsl: format!(
                    "tls(cert_path={}, key_path={})",
                    dsl_tls.cert_path, dsl_tls.key_path
                ),
                toml: format!(
                    "tls(cert_path={}, key_path={})",
                    toml_tls.cert_path, toml_tls.key_path
                ),
            });
        }
        _ => {}
    }
    // DSL declares TLS (TOML silent or equal) — the DSL value is runtime;
    // DSL-silent keeps TOML's TLS untouched.
    if let Some(dsl_tls) = &dsl.tls {
        toml.tls = Some(dsl_tls.clone());
    }
    // Caps, presence-based: both declared and different → hard conflict
    // naming both sources and both values.
    for (key, dsl_cap, toml_cap) in [
        ("max_tools", dsl.max_tools, toml.max_tools),
        ("max_resources", dsl.max_resources, toml.max_resources),
    ] {
        if let (Some(dsl_value), Some(toml_value)) = (dsl_cap, toml_cap)
            && dsl_value != toml_value
        {
            return Err(McpError::ConfigConflict {
                server: server.to_string(),
                key,
                dsl: dsl_value.to_string(),
                toml: toml_value.to_string(),
            });
        }
    }
    // One side declared → that side wins; neither → `None` stands (the
    // 128 default is applied after this merge, at listener
    // materialization — never here, where it could shadow a decision).
    toml.max_tools = dsl.max_tools.or(toml.max_tools);
    toml.max_resources = dsl.max_resources.or(toml.max_resources);
    Ok(toml)
}

/// What a started consumer registered — drives `stop` cleanup.
enum Registration {
    Tool { name: String },
    Resource { uri: String },
}

/// A started consumer's resources, released by `stop`.
struct Running {
    registration: Registration,
    handle: Arc<McpListenerHandle>,
    /// Route id this consumer registered its plan under (Task 2.6) —
    /// unregistered from the bind's security book on stop.
    route_id: String,
    /// Owner liveness token for the registry entry (ADR-0068): the entry
    /// holds a `Weak` view of this strong `Arc`. The consumer dying without
    /// a stop — task abort, unwind, plain drop — kills the token, so the
    /// dead entry is replaced by the next registration or pruned lazily.
    owner: Arc<()>,
    /// The bridge task (detached by `start`); taken by
    /// [`Consumer::background_task_handle`] for runtime monitoring.
    bridge: Option<JoinHandle<Result<(), CamelError>>>,
}

/// Server-role (Consumer) endpoint for `mcp:<server>/tool/<name>` and
/// `mcp:<server>/resource/<name>` URIs.
pub struct McpConsumer {
    operation: McpEndpointUri,
    server_configs: Arc<HashMap<String, McpServerConfig>>,
    /// Security context wired by the route controller before `start()`
    /// (plan + provider snapshot, Task 1.8/2.6). `None` for routes without
    /// route-level security — the consumer then registers a default
    /// `Public` plan (ADR-0061 Rule 4: public by default, gated per bind).
    security_ctx: Option<SecurityContext>,
    running: Option<Running>,
}

impl McpConsumer {
    pub fn new(
        operation: McpEndpointUri,
        server_configs: Arc<HashMap<String, McpServerConfig>>,
    ) -> Self {
        Self {
            operation,
            server_configs,
            security_ctx: None,
            running: None,
        }
    }
}

#[async_trait]
impl Consumer for McpConsumer {
    async fn start(&mut self, ctx: ConsumerContext) -> Result<(), CamelError> {
        // (a) Resolve the named server's config. Consumer START fails fast on
        // an unknown server (the producer resolves its remote at creation
        // instead) so bind-policy failures surface through the consumer.
        let server = self.operation.server().to_owned();
        let toml_cfg = self.server_configs.get(&server).cloned().ok_or_else(|| {
            McpError::Endpoint(format!("MCP server '{server}' not found in config"))
        })?;

        // (a2) DSL listener ownership: on a route lowered from an `mcp:` DSL
        // block (the endpoint URI carries `mcp.declared.*` parameters), the
        // DSL `bind`/`tls` and any DECLARED caps ARE the runtime values —
        // merged into the TOML entry, which keeps supplying the keys with
        // no DSL counterpart (`allowed_hosts`, `security_policy`). A key
        // declared by both sides with different values fails start naming
        // both sources (spec scenario 'TOML/DSL conflict fails startup');
        // a route without declared parameters is TOML-only and takes the
        // config verbatim.
        let cfg = match self.operation.declared_server() {
            Some(declared) => merge_declared_server(&server, toml_cfg, declared)?,
            None => toml_cfg,
        };

        // (b) Bind policy: fail-closed config checks (IP-literal bind,
        // non-zero caps) propagate; the loopback classification feeds the
        // exposure gate below. The former `security_policy` presence gate was
        // removed in Task 2.9 — public exposure is the kernel gate's call.
        let is_loopback = validate_server_policy(&server, &cfg)?.is_none();

        // (b2) Task 2.6 kernel migration: register this route's compiled
        // plan with the per-bind dispatch-security book, then run the
        // ADR-0061 per-bind exposure gate over every plan on the bind
        // (this route's included). This REPLACES the former warn-only
        // non-loopback advisory: non-loopback binds exposing Public routes
        // refuse to start unless the operator acknowledged the bind
        // (refuse-without-ack), and an acknowledged bind warns permanently
        // (inside the gate). Runs before any socket is bound — a refused
        // route never spawns a listener.
        let registry = McpServerRegistry::global();
        let route_id = ctx.route_id().to_owned();
        let security = registry.bind_security(&cfg.bind);
        let (plan, providers) = match self.security_ctx.as_ref() {
            // A route the controller wires with a security context carries a
            // compiled plan (Task 1.8 every-server-route invariant). A
            // missing plan here means un-wired compilation — fail closed
            // rather than downgrade declared security to Public
            // (ADR-0061 Rule 5).
            Some(sec_ctx) => match sec_ctx.plan.clone() {
                Some(plan) => (plan, sec_ctx.providers.clone()),
                None => {
                    return Err(CamelError::RouteError(format!(
                        "route '{route_id}' declares security but carries no compiled plan"
                    )));
                }
            },
            // No security context: the route declared no route-level
            // security — Public by default, still gated (ADR-0061 Rule 4).
            None => (default_public_plan(), None),
        };
        let owned = security.plans_snapshot();
        let mut plan_refs: Vec<(&str, &RouteSecurityPlan)> =
            owned.iter().map(|(id, plan)| (id.as_str(), plan)).collect();
        plan_refs.push((route_id.as_str(), &plan));
        camel_auth::enforce_bind_exposure_gate(
            &cfg.bind,
            is_loopback,
            &plan_refs,
            registry.acknowledged(&cfg.bind),
        )?;
        // The plan is registered under this consumer's owner token
        // (ADR-0068): a live incumbent keeps its plan, and a failed start
        // or a late stop can only release a plan this consumer owns.
        let owner = Arc::new(());
        security.register_plan(
            &route_id,
            plan.clone(),
            providers.clone(),
            Arc::downgrade(&owner),
        );

        // (c) The shared listener for this bind (the first consumer spawns
        // it; later consumers reuse the handle).
        let handle = match registry.get_or_spawn(&cfg.bind, &cfg).await {
            Ok(handle) => handle,
            Err(e) => {
                security.unregister_plan_owned(&route_id, &Arc::downgrade(&owner));
                return Err(e.into());
            }
        };

        // No commit here (holistic review round 4): the fresh-listener path
        // commits inside `spawn` BEFORE the serve task can accept, and the
        // existing-listener path commits atomically with the winning
        // `register_plan_takeover` in (d). A start that fails before either
        // point must not latch the bind.

        // (d) Duplicate guard + register. The registry rejects live-owner
        // duplicates atomically (see `register`), so the pre-check here is
        // only a friendly-error fast path that lets the second consumer fail
        // before spawning a bridge. It consults liveness
        // (`name_taken_by_live_owner` / `uri_taken_by_live_owner`) so a dead
        // owner's lingering entry — a consumer that dropped without a
        // stop — does not veto a legal takeover: `register` replaces the
        // dead entry. The registry's
        // atomic rejection is what actually prevents two concurrent
        // same-key starts from silently overwriting the first registration
        // (stranding the first route's channel).
        // Any failure here releases the plan registered in (b2)
        // owner-conditionally (ADR-0068): a refused duplicate start cannot
        // remove a live incumbent's plan.
        let (registration, bridge) = match self.operation.clone() {
            McpEndpointUri::Tool {
                name,
                input_schema,
                description,
                annotations,
                ..
            } => {
                if handle.tool_registry.name_taken_by_live_owner(&name) {
                    security.unregister_plan_owned(&route_id, &Arc::downgrade(&owner));
                    return Err(McpError::Endpoint(format!(
                        "tool '{name}' is already registered on MCP server '{server}' — a \
                         second consumer for the same tool name is refused"
                    ))
                    .into());
                }
                let (tx, rx) = mpsc::channel(INVOCATION_BUFFER);
                if let Err(e) = handle.tool_registry.register_with_plan(
                    name.clone(),
                    route_id.clone(),
                    tx,
                    input_schema,
                    Arc::downgrade(&owner),
                    Some(plan.clone()),
                    ToolMetadata {
                        description,
                        annotations,
                    },
                ) {
                    security.unregister_plan_owned(&route_id, &Arc::downgrade(&owner));
                    return Err(e.into());
                }
                // ADR-0068: winner re-assertion — entry ownership proves
                // route identity. This consumer won the tool entry; make
                // its plan own the route so the duplicate guard's loser
                // cannot strip the plan behind the live entry.
                security.register_plan_takeover(
                    &route_id,
                    plan.clone(),
                    providers.clone(),
                    Arc::downgrade(&owner),
                );
                (
                    Registration::Tool { name },
                    spawn_tool_bridge(rx, ctx.clone()),
                )
            }
            McpEndpointUri::Resource { resource_uri, .. } => {
                // While a skills root is configured the catalog owns the
                // `skill://` namespace (spec: a skill URI route conflicts
                // with a skills root). One URI has exactly one owner; the
                // route refuses to start so the catalog read path is never
                // shadowed.
                if resource_uri.starts_with("skill://") && handle.skills.is_some() {
                    security.unregister_plan_owned(&route_id, &Arc::downgrade(&owner));
                    return Err(McpError::Endpoint(format!(
                        "resource '{resource_uri}' conflicts with the skills catalog on this bind"
                    ))
                    .into());
                }
                if handle
                    .resource_registry
                    .uri_taken_by_live_owner(&resource_uri)
                {
                    security.unregister_plan_owned(&route_id, &Arc::downgrade(&owner));
                    return Err(McpError::Endpoint(format!(
                        "resource '{resource_uri}' is already registered on MCP server \
                         '{server}' — a second consumer for the same resource URI is refused"
                    ))
                    .into());
                }
                let (tx, rx) = mpsc::channel(INVOCATION_BUFFER);
                if let Err(e) = handle.resource_registry.register_with_plan(
                    resource_uri.clone(),
                    route_id.clone(),
                    tx,
                    Arc::downgrade(&owner),
                    Some(plan.clone()),
                ) {
                    security.unregister_plan_owned(&route_id, &Arc::downgrade(&owner));
                    return Err(e.into());
                }
                // ADR-0068: winner re-assertion — entry ownership proves
                // route identity. This consumer won the resource entry;
                // make its plan own the route so the duplicate guard's
                // loser cannot strip the plan behind the live entry.
                security.register_plan_takeover(
                    &route_id,
                    plan.clone(),
                    providers.clone(),
                    Arc::downgrade(&owner),
                );
                (
                    Registration::Resource { uri: resource_uri },
                    spawn_resource_bridge(rx, ctx.clone()),
                )
            }
            operation => {
                security.unregister_plan_owned(&route_id, &Arc::downgrade(&owner));
                return Err(CamelError::EndpointCreationFailed(format!(
                    "MCP consumer cannot start for producer operation {operation:?}"
                )));
            }
        };

        // (f) Readiness, in order: registry first (the tool/resource appears
        // in `tools/list` / `resources/list`), then the runtime handshake —
        // bind, register, and bridge are all done at this point.
        match &registration {
            Registration::Tool { name } => handle.tool_registry.mark_ready(name),
            Registration::Resource { uri } => handle.resource_registry.mark_ready(uri),
        }
        ctx.mark_ready();

        self.running = Some(Running {
            registration,
            handle,
            route_id,
            owner,
            bridge: Some(bridge),
        });
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        let Some(running) = self.running.take() else {
            return Ok(());
        };

        // Unregister FIRST: subsequent dispatch resolves `None` and maps to a
        // clean MCP method error instead of awaiting a dead channel. The
        // unregister is owner-conditional (ADR-0068): a late stop of a dead
        // owner cannot delete a replacement's entry. The bind-security plan
        // goes with it, also owner-conditionally: a late stop cannot remove
        // a live replacement's plan (that would drop dispatch to
        // unauthenticated pass-through).
        match &running.registration {
            Registration::Tool { name } => {
                running
                    .handle
                    .tool_registry
                    .unregister_owned(name, &Arc::downgrade(&running.owner));
            }
            Registration::Resource { uri } => {
                running
                    .handle
                    .resource_registry
                    .unregister_owned(uri, &Arc::downgrade(&running.owner));
            }
        }
        running
            .handle
            .security
            .unregister_plan_owned(&running.route_id, &Arc::downgrade(&running.owner));

        // Cancel the bridge if we still own it (it may be parked on `recv`
        // while external sender clones keep the channel open), then release
        // the shared-listener handle.
        if let Some(ref bridge) = running.bridge {
            bridge.abort();
        }
        drop(running);
        Ok(())
    }

    fn concurrency_model(&self) -> ConcurrencyModel {
        // Inbound server consumer — each invocation is answered by its own
        // spawned bridge task, so invocations run concurrently.
        ConcurrencyModel::Concurrent { max: None }
    }

    // The consumer binds a listener (get_or_spawn) and registers inside
    // start(); Explicit startup makes the runtime await that before treating
    // the route as started (bind failures fail the route, rc-w1u9 shape).
    fn startup_mode(&self) -> ConsumerStartupMode {
        ConsumerStartupMode::Explicit
    }

    fn background_task_handle(&mut self) -> Option<JoinHandle<Result<(), CamelError>>> {
        self.running.as_mut()?.bridge.take()
    }

    fn set_security_context(&mut self, ctx: SecurityContext) {
        self.security_ctx = Some(ctx);
    }
}

/// The default plan for a route that declared no route-level security
/// (ADR-0061 Rule 4): Public, no providers, no credential sources. The
/// per-bind exposure gate still sees it — a bare route on a non-loopback
/// bind needs operator acknowledgement exactly like a declared-Public one.
fn default_public_plan() -> RouteSecurityPlan {
    RouteSecurityPlan {
        access_mode: AccessMode::Public,
        provider_ref: None,
        transport: TransportId::Mcp,
        credential_sources: vec![],
        audience_binding: None,
    }
}

/// The generic internal-error body, parsed once per process.
///
/// [`camel_api::error_projection::INTERNAL_ERROR_BODY_JSON`] stays the single
/// source of the wording; this only avoids re-parsing it per failure.
static INTERNAL_ERROR_BODY: std::sync::LazyLock<serde_json::Value> =
    std::sync::LazyLock::new(|| {
        serde_json::from_str(camel_api::error_projection::INTERNAL_ERROR_BODY_JSON)
            .expect("INTERNAL_ERROR_BODY_JSON must parse") // allow-unwrap
    });

/// Project a bridge failure into a client-visible tool-result payload.
///
/// Business errors keep only the ADR-0097 operator-authored `code`/`kind`;
/// their exchange-derived `message`/`data` are log-only. Every other variant
/// collapses to the generic constant — the bridge never forwards `Display`
/// text, which can carry URLs, guard wording, and upstream type names.
///
/// Classification resolves a cleanup carry ([`CamelError::WithCleanup`])
/// through [`CamelError::primary`] (bd `rc-6vsyd`), so a transacted block's
/// business failure projects as its business envelope. The cleanup context is
/// never projected, and `message`/`data` stay log-only.
fn project_failure(error: &CamelError) -> serde_json::Value {
    match error.primary() {
        CamelError::Business { code, kind, .. } => {
            camel_api::error_projection::business_envelope(code, kind)
        }
        _ => INTERNAL_ERROR_BODY.clone(),
    }
}

/// Route-facing bridge for one tool consumer: turns registry-delivered
/// [`McpToolInvocation`]s into request-reply Exchanges.
///
/// Each invocation is handled in its own spawned task so the bridge keeps
/// accepting while earlier invocations are still in the pipeline —
/// concurrent `tools/call` requests are served concurrently.
fn spawn_tool_bridge(
    mut rx: mpsc::Receiver<McpToolInvocation>,
    ctx: ConsumerContext,
) -> JoinHandle<Result<(), CamelError>> {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = ctx.cancelled() => break,
                invocation = rx.recv() => {
                    let Some(mut invocation) = invocation else { break };
                    let ctx = ctx.clone();
                    tokio::spawn(async move {
                        // Do not inject into a shutting-down pipeline
                        // (camel-http 503-on-cancel precedent).
                        let result = if ctx.is_cancelled() {
                            Err(CamelError::ConsumerStopping)
                        } else {
                            // Carry the wire headers onto the Exchange input so
                            // the route-level `SecurityPolicy` evaluates
                            // credentials (e.g. `Authorization`) exactly as
                            // camel-http routes do.
                            let mut msg = Message::new(Body::Json(invocation.arguments));
                            for (name, value) in &invocation.headers {
                                msg.set_header(
                                    name.clone(),
                                    serde_json::Value::String(value.clone()),
                                );
                            }
                            let mut exchange = Exchange::new(msg);
                            // Kernel-minted carrier (Task 2.6): the adapter
                            // authenticated this invocation before dispatch;
                            // the typed principal rides the Exchange so the
                            // pipeline's policy layer (and Task 2.9's
                            // dispatch check) sees a verified identity.
                            if let Some(principal) = &invocation.principal {
                                install_carrier(&mut exchange, principal);
                            }
                            // The adapter stops waiting at the dispatch bound;
                            // once its receiver is gone, drop the
                            // `send_and_wait` future (the rc-29t24 contract
                            // cancels the route exchange) and answer nothing.
                            tokio::select! {
                                result = ctx.send_and_wait(exchange) => result,
                                _ = invocation.reply.closed() => {
                                    tracing::warn!(
                                        tool = %invocation.name,
                                        "tool dispatch abandoned by the adapter"
                                    );
                                    return;
                                }
                            }
                        };
                        // The structured `is_error` flag is set ONLY on a
                        // genuine failure: a failed exchange, a propagated
                        // output error, or a body materialization failure. A
                        // successful route that happens to produce an
                        // `{"error": ...}` payload stays `is_error: false` —
                        // hosts must not sniff content. Failure bodies are
                        // projected (ADR-0097): business errors keep
                        // `code`/`kind`, everything else collapses to the
                        // generic constant, and the detail goes to a WARN log
                        // only.
                        let (content, is_error) = match result {
                            Ok(mut out) => {
                                let carried = out.error.take();
                                match carried {
                                    Some(e) => {
                                        tracing::warn!(
                                            tool = %invocation.name,
                                            error = %e,
                                            "tool dispatch failed"
                                        );
                                        (project_failure(&e), true)
                                    }
                                    None => body_to_json(out.input.body, &invocation.name).await,
                                }
                            }
                            Err(e) => {
                                tracing::warn!(
                                    tool = %invocation.name,
                                    error = %e,
                                    "tool dispatch failed"
                                );
                                (project_failure(&e), true)
                            }
                        };
                        // A dropped reply means the dispatcher gave up; the
                        // invocation is answered or discarded on that side.
                        let _ = invocation
                            .reply
                            .send(McpToolResult { content, is_error });
                    });
                }
            }
        }
        Ok(())
    })
}

/// Route-facing bridge for one resource consumer: turns registry-delivered
/// [`McpResourceRead`]s into request-reply Exchanges (same shape as
/// [`spawn_tool_bridge`]).
fn spawn_resource_bridge(
    mut rx: mpsc::Receiver<McpResourceRead>,
    ctx: ConsumerContext,
) -> JoinHandle<Result<(), CamelError>> {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = ctx.cancelled() => break,
                read = rx.recv() => {
                    let Some(mut read) = read else { break };
                    let ctx = ctx.clone();
                    tokio::spawn(async move {
                        let result = if ctx.is_cancelled() {
                            Err(CamelError::ConsumerStopping)
                        } else {
                            // Body carries the requested resource URI — the
                            // route's representation of the read. Wire headers
                            // ride the Exchange input for the route-level
                            // `SecurityPolicy` (see the tool bridge); the
                            // adapter-minted carrier rides the Exchange the
                            // same way (Task 2.6).
                            let mut msg = Message::new(Body::Text(read.uri.clone()));
                            for (name, value) in &read.headers {
                                msg.set_header(
                                    name.clone(),
                                    serde_json::Value::String(value.clone()),
                                );
                            }
                            let mut exchange = Exchange::new(msg);
                            if let Some(principal) = &read.principal {
                                install_carrier(&mut exchange, principal);
                            }
                            // Same abandonment shape as the tool bridge: the
                            // dropped `send_and_wait` future cancels the route
                            // exchange (rc-29t24 contract).
                            tokio::select! {
                                result = ctx.send_and_wait(exchange) => result,
                                _ = read.reply.closed() => {
                                    tracing::warn!(
                                        uri = %camel_api::redact::redact_url_fail_closed(&read.uri),
                                        "resource read abandoned by the adapter"
                                    );
                                    return;
                                }
                            }
                        };
                        let resource = match result {
                            Ok(mut out) => match out.error.take() {
                                Some(e) => {
                                    tracing::warn!(
                                        uri = %camel_api::redact::redact_url_fail_closed(&read.uri),
                                        error = %e,
                                        "resource read failed"
                                    );
                                    projected_resource(&read.uri, &e)
                                }
                                None => body_to_resource(out, &read.uri).await,
                            },
                            Err(e) => {
                                tracing::warn!(
                                    uri = %camel_api::redact::redact_url_fail_closed(&read.uri),
                                    error = %e,
                                    "resource read failed"
                                );
                                projected_resource(&read.uri, &e)
                            }
                        };
                        let _ = read.reply.send(resource);
                    });
                }
            }
        }
        Ok(())
    })
}

/// The failure shape of one resource read: the ADR-0097 envelope
/// ([`project_failure`]) as `application/json` content. The detail lives in
/// the caller's WARN event only.
fn projected_resource(uri: &str, error: &CamelError) -> McpResource {
    McpResource {
        uri: uri.to_owned(),
        content: project_failure(error).to_string().into_bytes(),
        mime_type: "application/json".to_owned(),
    }
}

/// Serialize a route output body into tool-result content.
///
/// Returns `(content, is_error)`: `is_error` is true only when the body
/// materialization itself failed (oversize or unreadable stream), never based
/// on what the content contains. A materialization failure projects through
/// [`project_failure`] (generic constant) and logs the detail in a WARN event
/// naming `tool`.
///
/// `Json` bodies pass through as JSON; textual bodies become JSON strings;
/// bytes are best-effort UTF-8; empty bodies become `null`; streams are
/// materialized (bounded) and treated as bytes.
async fn body_to_json(body: Body, tool: &str) -> (serde_json::Value, bool) {
    match body {
        Body::Json(value) => (value, false),
        Body::Text(s) => (serde_json::Value::String(s), false),
        Body::Xml(s) => (serde_json::Value::String(s), false),
        other => match other.into_bytes(MAX_STREAM_BODY_BYTES).await {
            Ok(bytes) if bytes.is_empty() => (serde_json::Value::Null, false),
            Ok(bytes) => (
                serde_json::Value::String(String::from_utf8_lossy(&bytes).into_owned()),
                false,
            ),
            Err(e) => {
                tracing::warn!(
                    tool = %tool,
                    error = %e,
                    "tool output materialization failed"
                );
                (project_failure(&e), true)
            }
        },
    }
}

/// Materialize a route output body into resource content.
///
/// MIME type precedence: the output message's `Content-Type` header, then a
/// streamed body's metadata content type, then the
/// `application/octet-stream` default.
///
/// Read failures are never silent: a failed or oversize stream body projects
/// through [`project_failure`] (the same ADR-0097 envelope the resource bridge
/// uses for a route failure) as `application/json` content, and the detail
/// goes to a WARN event naming `uri` only.
async fn body_to_resource(out: Exchange, uri: &str) -> McpResource {
    let header_mime = out
        .input
        .header("Content-Type")
        .and_then(|value| value.as_str())
        .map(str::to_owned);

    let materialized: Result<(Vec<u8>, Option<String>), CamelError> = match out.input.body {
        Body::Json(value) => Ok((value.to_string().into_bytes(), None)),
        Body::Text(s) => Ok((s.into_bytes(), None)),
        Body::Xml(s) => Ok((s.into_bytes(), None)),
        Body::Stream(stream) => {
            let mime = stream.metadata.content_type.clone();
            Body::Stream(stream)
                .into_bytes(MAX_STREAM_BODY_BYTES)
                .await
                .map(|bytes| (bytes.to_vec(), mime))
        }
        other => other
            .into_bytes(MAX_STREAM_BODY_BYTES)
            .await
            .map(|bytes| (bytes.to_vec(), None)),
    };

    let (content, mime_type) = match materialized {
        Ok((bytes, stream_mime)) => (
            bytes,
            header_mime
                .or(stream_mime)
                .unwrap_or_else(|| "application/octet-stream".to_owned()),
        ),
        Err(e) => {
            tracing::warn!(
                uri = %camel_api::redact::redact_url_fail_closed(uri),
                error = %e,
                "resource body materialization failed"
            );
            (
                project_failure(&e).to_string().into_bytes(),
                "application/json".to_owned(),
            )
        }
    };

    McpResource {
        uri: uri.to_owned(),
        content,
        mime_type,
    }
}

#[cfg(test)]
mod tests {
    use super::{INTERNAL_ERROR_BODY, project_failure};
    use camel_api::{CamelError, TransactionError, TransactionOutcome};

    /// Wrap `error` the way `SqlSegment::finalize` does: a cleanup-context
    /// carry over the pipeline failure (bd `rc-6vsyd`).
    fn carried(error: CamelError) -> CamelError {
        error.with_cleanup(
            TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            TransactionOutcome::Detached,
        )
    }

    #[test]
    fn mcp_projects_a_carried_business_error_as_the_business_envelope() {
        let value = carried(CamelError::Business {
            code: "ORDER_NOT_FOUND".into(),
            kind: "not-found".into(),
            message: "m".into(),
            data: None,
        });

        let projected = project_failure(&value);

        assert_eq!(
            projected,
            camel_api::error_projection::business_envelope("ORDER_NOT_FOUND", "not-found")
        );
        assert!(projected.get("message").is_none());
        assert!(projected.get("data").is_none());
        assert!(projected.get("cleanup").is_none());
        assert_ne!(projected, *INTERNAL_ERROR_BODY);
    }

    #[test]
    fn mcp_projects_a_bare_business_error_unchanged() {
        let bare = CamelError::Business {
            code: "ORDER_NOT_FOUND".into(),
            kind: "not-found".into(),
            message: "m".into(),
            data: None,
        };
        let technical = carried(CamelError::ProcessorError("boom".into()));

        assert_eq!(
            project_failure(&bare),
            camel_api::error_projection::business_envelope("ORDER_NOT_FOUND", "not-found")
        );
        assert_eq!(project_failure(&technical), *INTERNAL_ERROR_BODY);
    }
}
