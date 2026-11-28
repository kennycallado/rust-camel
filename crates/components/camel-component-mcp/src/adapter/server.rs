//! rmcp server adapter (Consumer role): protocol baseline + discover + tool
//! and resource dispatch.
//!
//! [`McpServerAdapter`] implements rmcp's `ServerHandler` for one shared
//! listener: it advertises protocol `2026-07-28` as the sole supported
//! version and answers `server/discover` with the listener's identity and
//! tool/resource capabilities (spec: server advertises only 2026-07-28 via
//! discover). `tools/list` and `tools/call` dispatch through the tool
//! registry: ready tools only are listed, arguments are validated against
//! the registered input schema before any route sees them, and a validated
//! invocation travels to the tool route over its registry sender with a
//! one-shot reply. `resources/list` and `resources/read` dispatch the same
//! way through the resource registry; `prompts/list` and
//! `resources/subscribe` are declined as unsupported (spec: v1 protocol
//! surface — Prompts is deferred, subscriptions are legacy-only).
//!
//! # Version-rejection seam (documented deviation from design.md)
//!
//! Pre-`2026-07-28` rejection is rmcp 3.1.4's inline guard: the blanket
//! `Service<RoleServer> for H` impl validates each request's `_meta`
//! protocol version against `supported_protocol_versions()` BEFORE any
//! handler method runs, answering JSON-RPC `-32022` with
//! `data: {requested, supported: ["2026-07-28"]}` (single-channel: the
//! JSON-RPC error is the whole reply; no extra HTTP 400 of our own). That
//! path exposes no handler hook, so the one-`warn!`-per-rejection contract
//! (spec: pre-2026-07-28 request is rejected) is surfaced at the nearest
//! observable point: [`warn_protocol_rejections`], an axum layer that
//! inspects JSON replies for `-32022` and emits exactly one `warn!` naming
//! the peer (axum `ConnectInfo`) and the rejected version (`data.requested`).
//!
//! The mount disables `legacy_session_mode`, so every POST routes statelessly.
//! `initialize` requests are routed to the adapter, which answers them
//! fail-closed: non-`2026-07-28` offers receive `-32022`
//! (`UnsupportedProtocolVersionError` naming the baseline), while the
//! baseline version receives the server info. There is no session,
//! `Mcp-Session-Id`, or fallback-to-server-default path.

use std::borrow::Cow;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;

use axum::body::{Body, HttpBody as _};
use axum::extract::{ConnectInfo, Request};
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::ErrorData;
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, CancelTaskMethod,
    CancelTaskParams, ContentBlock, CreateTaskResult, DiscoverResult, ErrorCode,
    ExtensionCapabilities, GetSkillRequestParams, GetSkillResult, GetTaskMethod, GetTaskParams,
    GetTaskResult, Implementation, InitializeRequestParams, InitializeResult, ListPromptsResult,
    ListResourcesResult, ListSkillsResult, ListToolsResult, PaginatedRequestParams,
    ProtocolVersion, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, ResourcesCapability, SKILLS_EXTENSION_ID, ServerCapabilities, ServerConfig,
    Skill, SkillFrontmatter, SkillResource, SkillResources, SubscribeRequestParams,
    TASKS_EXTENSION_ID, Task, Tool, ToolAnnotations, ToolsCapability, UpdateTaskMethod,
    UpdateTaskParams,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::task_manager::TaskOptions;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::{StreamableHttpServerConfig, StreamableHttpService};
use tokio::sync::{mpsc, oneshot};

use super::tasks::{
    TaskOwner, TasksState, drain_owners, principal_tag, run_tool_task, verify_owner,
};
use crate::headers::normalize_repeated;
use crate::registry::{McpBindSecurity, McpResourceRegistry, McpToolRegistry, ToolEntry};
use crate::skills::{McpSkillCatalog, McpSkillEntry};
use crate::types::{
    McpRequestHeaders, McpResource, McpResourceRead, McpToolInvocation, McpToolResult,
};
use camel_api::Body as CamelBody;
use camel_api::security_policy::{
    AccessMode, AudienceBinding, AuthContext, AuthorizationDecision, CredentialSource,
    RouteSecurityPlan, SecurityPolicy, TransportId,
};
use camel_api::{CamelError, Exchange, Message};
use camel_auth::AuthenticatedPrincipal;
use camel_auth::{extract_token_multi, install_carrier, kernel_authenticate};
use camel_json_schema::FormatMode;
use camel_json_schema::SchemaSource;
use camel_json_schema::SchemaSyntax;

/// The sole protocol version this server speaks (spec: baseline 2026-07-28).
const SUPPORTED_VERSIONS: &[ProtocolVersion] = &[ProtocolVersion::V_2026_07_28];

/// SEP-2549 non-cacheable list result: catalog is dynamic under readiness
/// gating, so clients must not reuse list responses.
const LIST_RESULT_TTL_MS: u64 = 0;

/// JSON-RPC code rmcp's inline guard answers unsupported versions with.
const UNSUPPORTED_PROTOCOL_VERSION_CODE: i64 = -32022;

/// Cap on a reply body inspected by the rejection warn layer (matches the
/// test recorder's cap; JSON-RPC replies are small). A JSON reply at or above
/// this size is never a `-32022` rejection, so the warn layer passes it
/// through untouched instead of buffering it.
#[doc(hidden)]
pub const MAX_INSPECTED_BODY_BYTES: usize = 1 << 20;

/// rmcp's DNS-rebinding guard defaults: the loopback authorities every
/// Streamable-HTTP server accepts unless the operator widens the list
/// (ADR-0033: keep loopback functional, add non-loopback names explicitly).
const RMCP_DEFAULT_ALLOWED_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

/// rmcp `ServerHandler` for one shared listener: the handle's registries
/// plus the identity derived from the listener's config bind.
///
/// `tools/list` / `tools/call` dispatch through the tool registry;
/// `resources/list` / `resources/read` dispatch through the resource
/// registry; `prompts/list` and `resources/subscribe` are declined
/// (unsupported surface).
#[derive(Clone)]
pub struct McpServerAdapter {
    tools: Arc<McpToolRegistry>,
    resources: Arc<McpResourceRegistry>,
    /// Per-bind dispatch-security book (Task 2.6): route plans + provider
    /// snapshot, consulted at the `request_headers` seam below for
    /// per-invocation kernel authentication.
    security: Arc<McpBindSecurity>,
    /// The listener's skills catalog, loaded once at spawn (`None` when the
    /// config declares no `skills_root` — the extension stays off). Read by
    /// `skills/list` and `skills/get`; its presence also drives the extension
    /// advertisement in [`capabilities`].
    pub(crate) skills: Option<Arc<McpSkillCatalog>>,
    /// The listener's tasks-extension state (`None` when the config declares
    /// no `tasks` block — the extension stays off). Its presence drives the
    /// tasks advertisement in [`capabilities`]; the task creation and
    /// runner path reads the rest.
    pub(crate) tasks: Option<Arc<TasksState>>,
    /// Per-bind bound applied by [`dispatch_bound`], from
    /// `McpServerConfig::dispatch_timeout_secs`: one `tools/call` or
    /// `resources/read` may wait this long for the route's one-shot reply
    /// before the caller gets a timeout error.
    dispatch_timeout: Duration,
    identity_name: String,
}

impl rmcp::ServerHandler for McpServerAdapter {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(capabilities(self.skills.is_some(), self.tasks.is_some()));
        info.protocol_version = ProtocolVersion::V_2026_07_28;
        info.server_info =
            Implementation::new(self.identity_name.clone(), env!("CARGO_PKG_VERSION"));
        info
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(SUPPORTED_VERSIONS)
    }

    async fn discover(
        &self,
        _context: RequestContext<RoleServer>,
    ) -> Result<DiscoverResult, ErrorData> {
        Ok(DiscoverResult::from_server_info(
            SUPPORTED_VERSIONS.to_vec(),
            self.get_info(),
        ))
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, ErrorData> {
        if !SUPPORTED_VERSIONS.contains(&request.protocol_version) {
            return Err(ErrorData::unsupported_protocol_version(
                request.protocol_version,
                SUPPORTED_VERSIONS,
            ));
        }

        context.peer.set_peer_info(request);
        Ok(self.get_info())
    }

    // ── Tool dispatch (Task 2.6) ──────────────────────────────────────────

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        // Readiness gating: only `mark_ready`ed tools are listed, each with
        // its registered input schema (spec: not-ready tools are hidden).
        // Per-entry visibility (Task 2.2): each entry is classified by its
        // captured plan against the caller's credentials, so a tool whose
        // route the caller cannot authenticate against stays hidden.
        // Operator-declared metadata (Task 2.3) rides along when present: the
        // metadata-less shape stays exactly the pre-metadata one (`Tool`'s
        // `skip_serializing_if` keeps absent fields off the wire).
        // (`Tool` is non-exhaustive, so it is built from its `Default`.)
        let headers = normalized_headers(&context);
        let mut tools = Vec::new();
        for entry in self.tools.ready_tools() {
            if !self
                .catalog_entry_visible(&entry.route_id, entry.plan.as_ref(), &headers)
                .await
            {
                continue;
            }
            let mut tool = Tool::default();
            tool.name = Cow::Owned(entry.name);
            tool.input_schema = Arc::new(input_schema_object(&entry.input_schema));
            if let Some(description) = entry.metadata.description {
                tool.description = Some(Cow::Owned(description));
            }
            // `ToolAnnotations` is `#[non_exhaustive]`, so the field set is
            // built through `from_raw` (exactly the five MCP hint fields).
            if let Some(annotations) = entry.metadata.annotations {
                tool.annotations = Some(ToolAnnotations::from_raw(
                    annotations.title,
                    annotations.read_only_hint,
                    annotations.destructive_hint,
                    annotations.idempotent_hint,
                    annotations.open_world_hint,
                ));
            }
            tools.push(tool);
        }
        Ok(ListToolsResult::with_all_items(tools)
            .with_ttl_ms(LIST_RESULT_TTL_MS)
            .with_cache_scope(CacheScope::Private))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        // Unknown tool (never registered, or unregistered by a stopped
        // consumer): clean method error, no Exchange, no dead channel.
        let Some(entry) = self.tools.resolve(&name) else {
            return Err(tool_unavailable(&name));
        };
        // Readiness call-time gate: a not-ready tool is hidden AND
        // uncallable (spec scenario), answered like an unknown one.
        if !entry.ready.load(Ordering::SeqCst) {
            return Err(tool_unavailable(&name));
        }
        let arguments = serde_json::Value::Object(request.arguments.unwrap_or_default());
        validate_arguments(&name, &entry.input_schema, &arguments)?;

        // Kernel gate at the request seam (Task 2.6): authenticate per the
        // serving route's plan BEFORE dispatch. A denial is answered in the
        // MCP idiom — an `isError` tool result carrying the denial — and
        // the route never sees the invocation.
        let headers = normalized_headers(&context);
        let principal = match kernel_authn(&self.security, &entry.route_id, &headers).await {
            KernelAuthn::Granted(principal) => Some(principal),
            KernelAuthn::Public => None,
            KernelAuthn::Denied(err) => {
                return Ok(CallToolResponse::Complete(CallToolResult::error(vec![
                    denial_content(&err),
                ])));
            }
        };

        // Tasks extension (Task 1.3): a caller that declares SEP-2663 task
        // support, on a tool the listener's `tasks` allowlist names, gets a
        // task handle instead of a request held open. Every other caller —
        // gate off, non-allowlisted tool, undeclaring caller — keeps the
        // synchronous flow below byte-for-byte.
        //
        // Authorization runs BEFORE task creation (spec: authentication and
        // authorization gates run before the handle is handed out). Kernel
        // authentication above only mints the principal; an `Authorized`
        // plan's policy is the
        // second gate, evaluated here through the same request-independent
        // catalog seam because a task handle is handed out before any route
        // sees the invocation. A policy that does not grant — or one that
        // reads request content, which that seam refuses — leaves the call on
        // the synchronous path below, where the route renders its own denial.
        if let Some(state) = self.tasks.as_deref()
            && state.allowed_tools.contains(&name)
            && context
                .client_capabilities()
                .is_some_and(|capabilities| capabilities.supports_tasks())
        {
            // The plan is resolved here, on the task branch only: the
            // synchronous path below never needs it (the route renders its own
            // denial), so it stays free of the registry lookup and prune.
            let plan = self.security.plan_for(&entry.route_id);
            let authorized = match (&plan, &principal) {
                (Some(plan), Some(principal)) => match &plan.access_mode {
                    AccessMode::Authorized(policy) => {
                        catalog_policy_grants(policy.as_ref(), plan.transport, principal, &headers)
                            .await
                    }
                    _ => true,
                },
                // An `Authorized` plan never authenticates as `Public`, and
                // any other non-`Public` plan would have been denied above:
                // only a `Public` plan may proceed without a principal.
                (Some(plan), None) => matches!(plan.access_mode, AccessMode::Public),
                (None, _) => true,
            };
            if authorized {
                return self
                    .call_tool_task(state, entry, name, arguments, headers, principal)
                    .await;
            }
        }

        let (reply_tx, reply_rx) = oneshot::channel();
        let invocation = McpToolInvocation {
            name: name.clone(),
            arguments,
            headers: mcp_request_headers(&headers),
            principal,
            reply: reply_tx,
        };
        let label = format!("tool '{name}'");
        let result = dispatch_bound(
            &entry.sender,
            invocation,
            reply_rx,
            tool_unavailable(&name),
            &label,
            self.dispatch_timeout,
        )
        .await?;
        Ok(CallToolResponse::Complete(tool_result(result)))
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        // Readiness gating: only `mark_ready`ed resources are listed (spec:
        // not-ready resources are hidden). Per-entry visibility (Task 2.2)
        // mirrors `tools/list`: an entry the caller cannot authenticate
        // against stays hidden. (`Resource` is non-exhaustive, so it is built
        // from its `new` constructor; the registry stores URIs only, so the
        // URI doubles as the programmatic name.)
        let headers = normalized_headers(&context);
        let mut resources = Vec::new();
        for entry in self.resources.ready_resources() {
            if !self
                .catalog_entry_visible(&entry.route_id, entry.plan.as_ref(), &headers)
                .await
            {
                continue;
            }
            resources.push(Resource::new(entry.uri.clone(), entry.uri));
        }
        Ok(ListResourcesResult::with_all_items(resources)
            .with_ttl_ms(LIST_RESULT_TTL_MS)
            .with_cache_scope(CacheScope::Private))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let uri = request.uri;
        let headers = normalized_headers(&context);
        // While a catalog exists it owns the `skill://` namespace (spec:
        // Resource URI addressing). Any other URI — and every URI on a
        // listener without a root — keeps the registry path below untouched.
        if let Some(catalog) = self.skills.as_deref()
            && uri.starts_with("skill://")
        {
            // Bind-level authentication first (Task 2.2): a hidden URI answers
            // before any lookup or path check, so a hidden and an unknown URI
            // run the same work and neither existence nor timing distinguishes
            // them.
            if !self.skills_visible(&headers).await {
                return Err(skill_unavailable(&uri));
            }
            // Manifest-first: a known URI is served from the immutable catalog,
            // so no path is ever resolved for it. Unknown URIs then get the
            // dot-dot check (spec: a dot-dot request URI is rejected) and, if
            // that passes, the same error a hidden URI answered above.
            if let Some(file) = catalog.file(&uri) {
                let contents = resource_contents(McpResource {
                    uri: uri.clone(),
                    content: file.bytes.to_vec(),
                    mime_type: file.mime_type.to_owned(),
                });
                return Ok(ReadResourceResponse::Complete(
                    ReadResourceResult::new(vec![contents])
                        .with_ttl_ms(LIST_RESULT_TTL_MS)
                        .with_cache_scope(CacheScope::Private),
                ));
            }
            if skill_uri_escapes(&uri) {
                return Err(ErrorData::invalid_params(
                    format!("skill path escapes the skills root: {uri}"),
                    None,
                ));
            }
            return Err(skill_unavailable(&uri));
        }
        // Unknown resource (never registered, or unregistered by a stopped
        // consumer): clean method error, no Exchange, no dead channel.
        let Some(entry) = self.resources.resolve(&uri) else {
            return Err(resource_unavailable(&uri));
        };
        // Readiness call-time gate: a not-ready resource is hidden AND
        // unreadable (spec scenario), answered like an unknown one.
        if !entry.ready.load(Ordering::SeqCst) {
            return Err(resource_unavailable(&uri));
        }
        // Kernel gate at the request seam (Task 2.6): a denial is answered
        // as the resource's error body — the route never sees the read.
        let principal = match kernel_authn(&self.security, &entry.route_id, &headers).await {
            KernelAuthn::Granted(principal) => Some(principal),
            KernelAuthn::Public => None,
            KernelAuthn::Denied(err) => {
                return Ok(ReadResourceResponse::Complete(ReadResourceResult::new(
                    vec![ResourceContents::text(err.to_string(), uri)],
                )));
            }
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        let read = McpResourceRead {
            uri: uri.clone(),
            headers: mcp_request_headers(&headers),
            principal,
            reply: reply_tx,
        };
        let label = format!("resource '{uri}'");
        let resource = dispatch_bound(
            &entry.sender,
            read,
            reply_rx,
            resource_unavailable(&uri),
            &label,
            self.dispatch_timeout,
        )
        .await?;
        Ok(ReadResourceResponse::Complete(ReadResourceResult::new(
            vec![resource_contents(resource)],
        )))
    }

    // ── Skills extension (Task 2.1) ───────────────────────────────────────

    async fn list_skills(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListSkillsResult, ErrorData> {
        // Defensive: rmcp answers `-32601` before dispatch when the extension
        // is not declared, so `self.skills` is always `Some` here.
        let Some(catalog) = self.skills.as_deref() else {
            return Ok(ListSkillsResult::with_all_items(Vec::new())
                .with_ttl_ms(LIST_RESULT_TTL_MS)
                .with_cache_scope(CacheScope::Private));
        };
        let cursor = request.and_then(|params| params.cursor);
        // Bind-level authentication (Task 2.2): a hidden caller sees an empty
        // catalog. A supplied cursor then validates exactly as it would
        // against an empty catalog — malformed, or every offset out of range.
        if !self.skills_visible(&normalized_headers(&context)).await {
            if cursor.is_some() {
                return Err(ErrorData::invalid_params("invalid skills cursor", None));
            }
            return Ok(ListSkillsResult::with_all_items(Vec::new())
                .with_ttl_ms(LIST_RESULT_TTL_MS)
                .with_cache_scope(CacheScope::Private));
        }
        let page = catalog
            .page(cursor.as_deref())
            .map_err(|_| ErrorData::invalid_params("invalid skills cursor", None))?;
        let skills = page
            .skills
            .iter()
            .map(rmcp_skill)
            .collect::<Result<Vec<_>, _>>()?;
        let mut result = ListSkillsResult::with_all_items(skills)
            .with_ttl_ms(LIST_RESULT_TTL_MS)
            .with_cache_scope(CacheScope::Private);
        result.next_cursor = page.next_cursor;
        Ok(result)
    }

    async fn get_skill(
        &self,
        request: GetSkillRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<GetSkillResult, ErrorData> {
        // Bind-level authentication (Task 2.2): a hidden skill answers like an
        // unknown one, so existence is not disclosed.
        if !self.skills_visible(&normalized_headers(&context)).await {
            return Err(skill_unavailable(&request.uri));
        }
        let Some(entry) = self
            .skills
            .as_deref()
            .and_then(|catalog| catalog.get(&request.uri))
        else {
            return Err(skill_unavailable(&request.uri));
        };
        Ok(GetSkillResult::new(rmcp_skill(entry)?)
            .with_ttl_ms(LIST_RESULT_TTL_MS)
            .with_cache_scope(CacheScope::Private))
    }

    // ── Tasks extension (Task 1.4) ────────────────────────────────────────

    async fn get_task(
        &self,
        request: GetTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<GetTaskResult, ErrorData> {
        let headers = normalized_headers(&context);
        handle_get_task(self, request, &headers).await
    }

    async fn update_task(
        &self,
        request: UpdateTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        let headers = normalized_headers(&context);
        handle_update_task(self, request, &headers).await
    }

    async fn cancel_task(
        &self,
        request: CancelTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        let headers = normalized_headers(&context);
        handle_cancel_task(self, request, &headers).await
    }

    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        Err(ErrorData::new(
            ErrorCode::METHOD_NOT_FOUND,
            "prompts are not supported by this server",
            None,
        ))
    }

    // Legacy-only surface: implementing it does not enable the legacy
    // lifecycle (`legacy_session_mode` is disabled in the mount below).
    // `resources/subscribe` is declined explicitly (spec: v1 protocol
    // surface).
    async fn subscribe(
        &self,
        _request: SubscribeRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        Err(ErrorData::new(
            ErrorCode::METHOD_NOT_FOUND,
            "resource subscriptions are not supported",
            None,
        ))
    }
}

// ── Tasks extension handlers (Task 1.4) ──────────────────────────────────
//
// The three `tasks/*` handlers are free functions so unit tests can drive the
// adapter's own code path (owner drain, verification, manager call) without an
// rmcp request context; the `ServerHandler` overrides above only normalize the
// headers and delegate here.

/// `tasks/get`: drain evicted owner bindings, verify the caller, and report
/// the task's current state.
pub(crate) async fn handle_get_task(
    adapter: &McpServerAdapter,
    request: GetTaskParams,
    headers: &http::HeaderMap,
) -> Result<GetTaskResult, ErrorData> {
    // Defensive: rmcp answers `-32601` before dispatch when the extension
    // is not declared, so `adapter.tasks` is always `Some` here.
    let Some(state) = adapter.tasks.as_deref() else {
        return Err(ErrorData::method_not_found::<GetTaskMethod>());
    };
    drain_owners(state);
    verify_owner(state, &adapter.security, &request.task_id, headers).await?;
    // `GetTaskResult::new` stamps `resultType: "complete"`: a status read,
    // not a task handle.
    Ok(GetTaskResult::new(
        state.manager.get_task(&request.task_id)?,
    ))
}

/// `tasks/update`: drain evicted owner bindings, verify the caller, and hand
/// the input responses to the manager.
pub(crate) async fn handle_update_task(
    adapter: &McpServerAdapter,
    request: UpdateTaskParams,
    headers: &http::HeaderMap,
) -> Result<(), ErrorData> {
    // Defensive: see `handle_get_task`.
    let Some(state) = adapter.tasks.as_deref() else {
        return Err(ErrorData::method_not_found::<UpdateTaskMethod>());
    };
    drain_owners(state);
    verify_owner(state, &adapter.security, &request.task_id, headers).await?;
    // Unknown, already-answered, or superseded keys are ignored by the
    // manager; the ack is empty and the new state is observed via
    // `tasks/get`.
    state
        .manager
        .update_task(&request.task_id, request.input_responses)?;
    Ok(())
}

/// `tasks/cancel`: drain evicted owner bindings, verify the caller, and
/// request cooperative cancellation.
pub(crate) async fn handle_cancel_task(
    adapter: &McpServerAdapter,
    request: CancelTaskParams,
    headers: &http::HeaderMap,
) -> Result<(), ErrorData> {
    // Defensive: see `handle_get_task`.
    let Some(state) = adapter.tasks.as_deref() else {
        return Err(ErrorData::method_not_found::<CancelTaskMethod>());
    };
    drain_owners(state);
    verify_owner(state, &adapter.security, &request.task_id, headers).await?;
    // Cooperative cancel: the ack is empty and the runner settles the
    // task's status (possibly to a non-cancelled terminal state).
    state.manager.cancel_task(&request.task_id)?;
    Ok(())
}

impl McpServerAdapter {
    /// Minimal adapter for unit tests in sibling adapter modules: empty
    /// registries, no skills catalog, and the given bind security book and
    /// tasks state.
    #[cfg(test)]
    pub(crate) fn test_fixture(
        security: Arc<McpBindSecurity>,
        tasks: Option<Arc<TasksState>>,
    ) -> Self {
        Self {
            tools: Arc::new(McpToolRegistry::new(8)),
            resources: Arc::new(McpResourceRegistry::new(8)),
            security,
            skills: None,
            tasks,
            dispatch_timeout: Duration::from_secs(crate::config::DEFAULT_DISPATCH_TIMEOUT_SECS),
            identity_name: "adapter-test".to_owned(),
        }
    }

    /// Per-entry catalog visibility (Task 2.2): a tool or resource is listed
    /// only when the caller can authenticate against the plan captured at
    /// registration.
    ///
    /// No captured plan (a pre-plan registration) and `Public` plans are
    /// listed to every caller. Otherwise the dispatch kernel path runs
    /// ([`kernel_authn_for`]) against the caller's normalized headers: a
    /// denial hides the entry. An `Authorized` plan additionally requires
    /// [`catalog_policy_grants`]; `Authenticated` needs only the principal.
    async fn catalog_entry_visible(
        &self,
        route_id: &str,
        plan: Option<&RouteSecurityPlan>,
        headers: &http::HeaderMap,
    ) -> bool {
        let Some(plan) = plan else {
            return true;
        };
        if matches!(plan.access_mode, AccessMode::Public) {
            return true;
        }
        let authn = kernel_authn_for(&self.security, route_id, plan, headers).await;
        self.plan_catalog_visible(plan, &authn, headers).await
    }

    /// The authentication/authorization tail shared by per-entry catalog
    /// visibility (Task 2.2) and bind-level skills visibility (Task 2.2):
    /// `Public` plans are visible to everyone, a denial hides the entry, and
    /// an `Authorized` plan additionally requires
    /// [`catalog_policy_grants`]; `Authenticated` needs only the principal.
    async fn plan_catalog_visible(
        &self,
        plan: &RouteSecurityPlan,
        authn: &KernelAuthn,
        headers: &http::HeaderMap,
    ) -> bool {
        match authn {
            KernelAuthn::Denied(_) => false,
            KernelAuthn::Public => true,
            KernelAuthn::Granted(principal) => match &plan.access_mode {
                AccessMode::Authorized(policy) => {
                    catalog_policy_grants(policy.as_ref(), plan.transport, principal, headers).await
                }
                _ => true,
            },
        }
    }

    /// Bind-level skills visibility (Task 2.2): the same kernel catalog rule
    /// as `tools/list`, applied to the catalog rather than one entry.
    ///
    /// Until the bind's first non-`Public` registration the catalog is
    /// public. Afterwards it is listed only when at least one live
    /// non-`Public` plan admits the caller; with no live protected plan it
    /// stays hidden (fail closed, sticky latch).
    ///
    /// Authentication runs at most once per distinct
    /// `(credential_sources, provider_ref, audience_binding, transport)` key —
    /// every field `kernel_authenticate` reads — while the policy decision
    /// runs once per plan, so two plans sharing the key but carrying different
    /// scopes are both evaluated. The cache is local to this call and holds no
    /// credential: a cached denial replays with a fixed message.
    async fn skills_visible(&self, headers: &http::HeaderMap) -> bool {
        if !self.security.protected_seen() {
            return true;
        }
        #[derive(PartialEq)]
        struct AuthKey {
            credential_sources: Vec<CredentialSource>,
            provider_ref: Option<String>,
            audience_binding: Option<AudienceBinding>,
            transport: TransportId,
        }
        struct AuthEntry {
            key: AuthKey,
            outcome: Result<AuthenticatedPrincipal, ()>,
        }
        let mut cache: Vec<AuthEntry> = Vec::new();
        for (route_id, plan) in self.security.plans_snapshot() {
            if matches!(plan.access_mode, AccessMode::Public) {
                continue;
            }
            let key = AuthKey {
                credential_sources: plan.credential_sources.clone(),
                provider_ref: plan.provider_ref.clone(),
                audience_binding: plan.audience_binding.clone(),
                transport: plan.transport,
            };
            let authn = match cache.iter().position(|entry| entry.key == key) {
                Some(index) => match cache[index].outcome.clone() {
                    Ok(principal) => KernelAuthn::Granted(principal),
                    Err(()) => KernelAuthn::Denied(CamelError::Unauthenticated(
                        "skills catalog: cached denial".into(),
                    )),
                },
                None => {
                    let authn = kernel_authn_for(&self.security, &route_id, &plan, headers).await;
                    let outcome = match &authn {
                        KernelAuthn::Granted(principal) => Ok(principal.clone()),
                        // A non-`Public` plan never reports `Public`; anything
                        // else than a granted principal fails closed.
                        KernelAuthn::Denied(_) | KernelAuthn::Public => Err(()),
                    };
                    cache.push(AuthEntry { key, outcome });
                    authn
                }
            };
            if self.plan_catalog_visible(&plan, &authn, headers).await {
                return true;
            }
        }
        false
    }

    /// Task-mode `tools/call` (Tasks extension, Task 1.3): dispatch the
    /// validated invocation to its route and answer with a task handle instead
    /// of holding the request open.
    ///
    /// The send happens BEFORE the task exists: a closed route channel keeps
    /// today's `tool_unavailable` answer, and a send that blocks past the
    /// dispatch deadline keeps [`dispatch_bound`]'s timeout error — neither
    /// creates a task. Once the route owns the invocation, the live-task cap
    /// decides: below the cap the call becomes a task; at the cap the call is
    /// served synchronously on the already-sent invocation.
    ///
    /// One deadline, computed before the send, bounds the whole call: the
    /// send and — at the cap — the fallback reply wait both ride it, so a
    /// task-mode call never waits longer than the synchronous bound however
    /// the two legs split it.
    async fn call_tool_task(
        &self,
        state: &TasksState,
        entry: ToolEntry,
        name: String,
        arguments: serde_json::Value,
        headers: http::HeaderMap,
        principal: Option<AuthenticatedPrincipal>,
    ) -> Result<CallToolResponse, ErrorData> {
        let label = format!("tool '{name}'");
        // Owner binding is captured before the principal moves into the
        // invocation: the provider-scoped tag the task methods re-authenticate
        // against (`None` for a public route).
        let principal_tag = principal.as_ref().map(principal_tag);
        let (reply_tx, reply_rx) = oneshot::channel();
        let invocation = McpToolInvocation {
            name: name.clone(),
            arguments,
            headers: mcp_request_headers(&headers),
            principal,
            reply: reply_tx,
        };
        // Both legs of this call (hand-off and, at the cap, the reply wait)
        // share one deadline, so the cap fallback cannot spend a second full
        // dispatch bound after a slow send.
        let deadline = tokio::time::Instant::now() + self.dispatch_timeout;
        match tokio::time::timeout_at(deadline, entry.sender.send(invocation)).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Err(tool_unavailable(&name)),
            Err(_) => {
                return Err(ErrorData::internal_error(
                    format!("{label} route did not reply within the dispatch timeout"),
                    None,
                ));
            }
        }

        // Sampled after the send, immediately before the spawn: the owner
        // record must describe the plan state at task creation, not the state
        // the bounded send could have outlived. A planned task whose plan
        // later disappears fails closed (task 1.4's read side).
        let owner = TaskOwner {
            planned: self.security.plan_for(&entry.route_id).is_some(),
            route_id: entry.route_id,
            principal_tag,
        };
        // Drain evicted owner bindings on the creation path too: the
        // `tasks/*` handlers only drain when a client polls, so a create-only
        // workload would otherwise keep stale entries for the listener's
        // lifetime. `drain_owners` retains every task the manager still
        // holds, so live entries (including anything already spawned) are
        // preserved.
        drain_owners(state);
        match spawn_task(state, owner, reply_rx, name) {
            Ok(seed) => Ok(CallToolResponse::Task(CreateTaskResult::new(seed))),
            Err(reply_rx) => {
                // Cap saturated: no task exists, so serve the call inline
                // under the same deadline the send already started from.
                let reply = match tokio::time::timeout_at(deadline, reply_rx).await {
                    Ok(Ok(reply)) => reply,
                    Ok(Err(_)) => {
                        return Err(ErrorData::internal_error(
                            format!("{label} route dropped its reply"),
                            None,
                        ));
                    }
                    Err(_) => {
                        return Err(ErrorData::internal_error(
                            format!("{label} route did not reply within the dispatch timeout"),
                            None,
                        ));
                    }
                };
                Ok(CallToolResponse::Complete(tool_result(reply)))
            }
        }
    }
}

/// Clean method-level error for a tool the listener will not dispatch:
/// unknown, stopped (unregistered), or not ready (hidden and uncallable).
fn tool_unavailable(name: &str) -> ErrorData {
    ErrorData::new(
        ErrorCode::METHOD_NOT_FOUND,
        format!("tool '{name}' is not available"),
        None,
    )
}

/// Clean method-level error for a resource the listener will not dispatch:
/// unknown, stopped (unregistered), or not ready (hidden and unreadable).
fn resource_unavailable(uri: &str) -> ErrorData {
    ErrorData::new(
        ErrorCode::METHOD_NOT_FOUND,
        format!("resource '{uri}' is not available"),
        None,
    )
}

/// Clean `-32602` error for a skill the listener will not serve: unknown URI,
/// or a skill hidden from the caller by catalog authentication. Existence is
/// not disclosed, so both answer the same message.
fn skill_unavailable(uri: &str) -> ErrorData {
    ErrorData::invalid_params(format!("skill '{uri}' is not available"), None)
}

/// True when a `skill://` URI carries a `..` path segment, raw or
/// percent-encoded.
///
/// Each `/`-separated raw segment is decoded on its own and then split on both
/// separators, so raw `..`, `%2e%2e`, `%2E%2E`, and `%2F`-joined escapes are
/// all caught while a literal backslash inside one file name stays data
/// unless it forms a `..` sub-segment. Decoding before splitting would turn an
/// encoded separator in a legal file name into a path boundary; no path is
/// ever resolved here — the check must answer `-32602` before the filesystem
/// is consulted.
fn skill_uri_escapes(uri: &str) -> bool {
    uri.split('/').any(|raw_segment| {
        percent_encoding::percent_decode_str(raw_segment)
            .decode_utf8_lossy()
            .split(['/', '\\'])
            .any(|segment| segment == "..")
    })
}

/// The inbound HTTP request headers, normalized per Task 2.5 (repeated
/// headers joined deterministically), from the rmcp request context.
///
/// rmcp injects the raw [`http::request::Parts`] (headers included) into the
/// request's extensions, reachable through the handler's `RequestContext`.
/// A request whose parts are absent (e.g. a non-HTTP transport) yields an
/// empty map — credential extraction then finds nothing and the kernel
/// fails closed exactly as it would for a headerless request.
fn normalized_headers(context: &RequestContext<RoleServer>) -> http::HeaderMap {
    let Some(parts) = context.extensions.get::<http::request::Parts>() else {
        return http::HeaderMap::new();
    };
    normalize_repeated(&parts.headers)
}

/// Project the normalized header map into the [`McpRequestHeaders`] map
/// (lowercased names, UTF-8 values only) carried on dispatch payloads.
fn mcp_request_headers(headers: &http::HeaderMap) -> McpRequestHeaders {
    let mut map = McpRequestHeaders::new();
    for (name, value) in headers.iter() {
        let Some(value) = value.to_str().ok() else {
            // Non-UTF-8 values cannot carry a credential; skipping keeps the
            // map honest (empty would fabricate a present-but-blank header).
            continue;
        };
        map.insert(name.as_str().to_ascii_lowercase(), value.to_owned());
    }
    map
}

/// Outcome of per-invocation kernel authentication (Task 2.6).
pub(super) enum KernelAuthn {
    /// Public plan (or no registered plan — pre-2.6 direct-drive route):
    /// no extraction, pass-through.
    Public,
    /// Non-Public plan + valid credential: the kernel-minted principal.
    Granted(AuthenticatedPrincipal),
    /// Non-Public plan + missing/invalid credential or wiring: the denial
    /// the caller renders in the MCP idiom.
    Denied(CamelError),
}

/// Authenticate one dispatch against the serving route's plan (ADR-0061
/// Rule 1: transports extract, the kernel authenticates).
///
/// Resolves the route's plan from the bind security book; a route with no
/// registered plan (pre-2.6 direct-drive route) passes through as `Public`.
/// The plan itself is evaluated by [`kernel_authn_for`], which the catalog
/// filter calls directly with the plan captured on the entry.
pub(super) async fn kernel_authn(
    security: &McpBindSecurity,
    route_id: &str,
    headers: &http::HeaderMap,
) -> KernelAuthn {
    let Some(plan) = security.plan_for(route_id) else {
        return KernelAuthn::Public;
    };
    kernel_authn_for(security, route_id, &plan, headers).await
}

/// Authenticate one request against an explicit plan: the shared kernel path
/// for dispatch and catalog discovery (Task 2.2).
///
/// `Public` plans skip extraction entirely; anything else extracts per
/// `plan.credential_sources` from the NORMALIZED headers (Task 2.5) —
/// first-match-wins source order — and hands the token to
/// `kernel_authenticate`. QueryParam sources never appear here: plan
/// compilation rejects them for the MCP transport (Task 1.8 capability
/// check), and the adapter has no URI to read one from anyway (the empty URI
/// keeps `extract_token_multi` honest).
///
/// The owner-verification path ([`super::tasks::verify_owner`]) calls this
/// with the plan it resolved, so the record check and the authentication
/// share one snapshot.
pub(super) async fn kernel_authn_for(
    security: &McpBindSecurity,
    route_id: &str,
    plan: &RouteSecurityPlan,
    headers: &http::HeaderMap,
) -> KernelAuthn {
    if matches!(plan.access_mode, AccessMode::Public) {
        return KernelAuthn::Public;
    }
    let Some(providers) = security.providers() else {
        return KernelAuthn::Denied(CamelError::Unauthenticated(format!(
            "route '{route_id}' has no provider registry snapshot; cannot authenticate"
        )));
    };
    let credentials = extract_token_multi(headers, &http::Uri::default(), &plan.credential_sources);
    let Some(credentials) = credentials else {
        return KernelAuthn::Denied(CamelError::Unauthenticated(format!(
            "no credential found for route '{route_id}' (credential sources exhausted)" // allow-secret
        )));
    };
    match kernel_authenticate(plan, &providers, &credentials).await {
        Ok(principal) => KernelAuthn::Granted(principal),
        Err(e) => KernelAuthn::Denied(e),
    }
}

/// Build the header-only Exchange a catalog policy decision runs against
/// (Task 2.2): the request headers as message headers, empty body.
///
/// The Exchange carries the request headers for parity with dispatch. By
/// contract, a policy granted discovery must not read Exchange content;
/// `is_request_independent` is the guard that keeps such a policy out of
/// discovery.
fn catalog_exchange(headers: &http::HeaderMap) -> Exchange {
    let mut exchange = Exchange::new(Message::new(CamelBody::Empty));
    for (name, value) in mcp_request_headers(headers) {
        exchange
            .input
            .set_header(name, serde_json::Value::String(value));
    }
    exchange
}

/// Run an `Authorized` plan's policy for catalog discovery (Task 2.2).
///
/// Only request-independent policies may render a grant: the listing has no
/// request content, so a policy whose decision depends on Exchange content
/// stays out of discovery (fail closed). The decision runs against a
/// header-only Exchange with the caller's typed principal installed, through
/// the same `evaluate` entry point as dispatch.
async fn catalog_policy_grants(
    policy: &dyn SecurityPolicy,
    transport: TransportId,
    principal: &AuthenticatedPrincipal,
    headers: &http::HeaderMap,
) -> bool {
    if !policy.is_request_independent() {
        return false;
    }
    let mut exchange = catalog_exchange(headers);
    install_carrier(&mut exchange, principal);
    let result = policy
        .evaluate(
            &mut exchange,
            &AuthContext {
                principal,
                transport,
            },
        )
        .await;
    matches!(result, Ok(AuthorizationDecision::Granted { .. }))
}

/// The tool-result content block carrying a kernel denial — the same
/// `{"error": ...}` shape the bridge error path produces for a failed
/// exchange, so hosts see one denial idiom.
fn denial_content(err: &CamelError) -> ContentBlock {
    ContentBlock::text(serde_json::json!({ "error": err.to_string() }).to_string())
}

/// One dispatch under the bind's configured dispatch timeout: send
/// `msg` to the route, await its one-shot reply, and map the three failure
/// modes to clean errors — a closed route channel (all receivers dropped) is
/// `unavailable`, a dropped reply names the route in `label`, and a route
/// slower than the bound gets a timeout error; the consumer bridge then
/// cancels the route exchange (rc-29t24 drop contract). A dead route is never
/// awaited unbounded, never panics. Callers keep only their success
/// projection.
async fn dispatch_bound<T, R>(
    sender: &mpsc::Sender<T>,
    msg: T,
    reply_rx: oneshot::Receiver<R>,
    unavailable: ErrorData,
    label: &str,
    timeout: Duration,
) -> Result<R, ErrorData> {
    let outcome = tokio::time::timeout(timeout, async {
        if sender.send(msg).await.is_err() {
            return Err(unavailable);
        }
        reply_rx.await.map_err(|_| {
            ErrorData::internal_error(format!("{label} route dropped its reply"), None)
        })
    })
    .await;
    match outcome {
        Ok(Ok(reply)) => Ok(reply),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(ErrorData::internal_error(
            format!("{label} route did not reply within the dispatch timeout"),
            None,
        )),
    }
}

/// Cap-checked task creation under [`TasksState::creation_gate`], so the
/// live-task cap is atomic across concurrent `tools/call` requests.
///
/// Returns the seed [`Task`] (durably observable before this returns, per
/// rmcp's spawn contract) on success, or hands the untouched reply receiver
/// back when the cap is saturated — the design serves such a call
/// synchronously, never failing it. The std `MutexGuard` lives only inside
/// this synchronous function, so it is never held across an await.
///
/// The spawned runner owns `reply_rx`: dropping it (cancel, TTL, or the end of
/// the reply arm) is the dispatch-release seam the bridge observes.
fn spawn_task(
    state: &TasksState,
    owner: TaskOwner,
    reply_rx: oneshot::Receiver<McpToolResult>,
    name: String,
) -> Result<Task, oneshot::Receiver<McpToolResult>> {
    let gate = state
        .creation_gate
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.manager.running_task_count() >= state.max_live_tasks {
        return Err(reply_rx);
    }
    let ttl = state.ttl;
    let seed = state.manager.spawn(
        TaskOptions::new()
            .with_ttl_ms(millis(ttl))
            .with_poll_interval_ms(millis(state.poll_interval)),
        move |ctx| Box::pin(run_tool_task(ctx, reply_rx, ttl, name)),
    );
    state
        .owners
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(seed.task_id.clone(), owner);
    drop(gate);
    Ok(seed)
}

/// A [`Duration`] as integer milliseconds for rmcp's `TaskOptions`: config
/// validation keeps the values far below the `u64` ceiling, so the clamp only
/// keeps the conversion total.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Validate `tools/call` arguments against the tool's registered input
/// schema (spec: Tool argument JSON Schema validation).
///
/// Compiles the schema per call via `camel-json-schema` (the shared crate also
/// used by `camel-processor`, which caches its compiled validator at
/// construction); tool schemas are small and per-listener, so per-call
/// compilation is an accepted tradeoff here. `SchemaSource::Inline` keeps
/// external `$ref`s fail-closed, and `FormatMode::DraftDefault` leaves format
/// handling to upstream's native draft and vocabulary defaults. An invalid
/// schema itself is a clean `invalid_params` error naming the tool; validation
/// failures travel in the error's `data.violations` array. No Exchange is
/// created for a rejected call.
fn validate_arguments(
    name: &str,
    input_schema: &serde_json::Value,
    arguments: &serde_json::Value,
) -> Result<(), ErrorData> {
    let schema = camel_json_schema::compile(
        &SchemaSource::Inline(input_schema.clone()),
        SchemaSyntax::Auto,
        FormatMode::DraftDefault,
    )
    .map_err(|error| {
        ErrorData::invalid_params(
            format!("tool '{name}' has an invalid input schema: {error}"),
            None,
        )
    })?;
    // Project only what is safe to show a caller: the upstream keyword and a
    // redacted instance path, never the validator's message text (which
    // embeds the instance value). 25-entry cap — enough for schema authoring,
    // bounded logs.
    let mut violations: Vec<String> = schema
        .redacted_violations(arguments)
        .into_iter()
        .map(|violation| format!("{} at {}", violation.keyword, violation.instance_path))
        .collect();
    violations.truncate(25);
    if violations.is_empty() {
        Ok(())
    } else {
        Err(ErrorData::invalid_params(
            format!("tool '{name}' arguments failed input schema validation"),
            Some(serde_json::json!({ "violations": violations })),
        ))
    }
}

/// Project a registry schema (`serde_json::Value`) into rmcp's `JsonObject`
/// (`Arc<Map<String, Value>>`). A non-object schema cannot be expressed and
/// degrades to an empty object — the schema's invalidity surfaces at
/// `tools/call` time with a clean error instead.
fn input_schema_object(
    input_schema: &serde_json::Value,
) -> serde_json::Map<String, serde_json::Value> {
    input_schema.as_object().cloned().unwrap_or_default()
}

/// Convert a route's [`McpToolResult`] into the `tools/call` result, shared by
/// the synchronous dispatch path and the task runner (so a task's `result` is
/// exactly what the caller would have received inline).
///
/// The bridge's structured flag (true only on a genuine route failure) drives
/// failure semantics: hosts see `isError` rather than a successful result. The
/// flag is never derived by sniffing the content for an "error" key — a
/// successful route reply shaped `{"error": null}` or as a JSON-RPC envelope
/// stays success.
pub(super) fn tool_result(result: McpToolResult) -> CallToolResult {
    let blocks = vec![content_block(result.content)];
    if result.is_error {
        CallToolResult::error(blocks)
    } else {
        CallToolResult::success(blocks)
    }
}

/// Convert a route's [`McpToolResult`] content into the `tools/call` result
/// content-block shape: a JSON string becomes the text verbatim, anything
/// else is serialized to its compact JSON form as the text.
fn content_block(content: serde_json::Value) -> ContentBlock {
    match content {
        serde_json::Value::String(text) => ContentBlock::text(text),
        other => ContentBlock::text(other.to_string()),
    }
}

/// Convert a route's [`McpResource`] into rmcp resource contents, carrying
/// the resource's declared MIME type through. Textual MIME types render as
/// `TextResourceContents` only when the bytes are valid UTF-8 (a lossy
/// conversion would silently corrupt a JSON/XML payload with U+FFFD at a
/// host trust boundary); non-textual MIME types — and textual ones whose
/// bytes are not valid UTF-8 — render as `BlobResourceContents`
/// (base64-encoded) so the raw bytes survive the JSON-RPC hop losslessly.
fn resource_contents(resource: McpResource) -> ResourceContents {
    let McpResource {
        uri,
        content,
        mime_type,
    } = resource;
    if !is_textual_mime(&mime_type) {
        return ResourceContents::blob(BASE64_STANDARD.encode(&content), uri)
            .with_mime_type(mime_type);
    }
    match String::from_utf8(content) {
        Ok(text) => ResourceContents::text(text, uri).with_mime_type(mime_type),
        // Invalid UTF-8 in a textual MIME: fall back to the blob branch so
        // the bytes survive intact instead of being mangled lossily.
        Err(err) => ResourceContents::blob(BASE64_STANDARD.encode(err.into_bytes()), uri)
            .with_mime_type(mime_type),
    }
}

/// True when `mime` denotes textual content (rendered as text rather than a
/// base64 blob): `text/*`, or a JSON/XML-flavoured application type. MIME
/// types are case-insensitive, so the base type is lowercased before
/// matching; any parameters (after `;`) are ignored.
fn is_textual_mime(mime: &str) -> bool {
    let base = mime.split(';').next().unwrap_or(mime).to_ascii_lowercase();
    base.starts_with("text/") || base.contains("json") || base.contains("xml")
}

/// Project one catalog entry into rmcp's SEP-2640 `Skill`: the stored
/// frontmatter JSON becomes `SkillFrontmatter`, and every manifest file
/// becomes a `SkillResource` carrying the digest and size of the stored
/// bytes.
///
/// Frontmatter was validated as a JSON object with string `name` and
/// `description` at load time; a conversion failure here is therefore an
/// internal error, not a caller error.
fn rmcp_skill(entry: &McpSkillEntry) -> Result<Skill, ErrorData> {
    let frontmatter: SkillFrontmatter =
        serde_json::from_value(entry.frontmatter.clone()).map_err(|error| {
            ErrorData::internal_error(
                format!(
                    "skill '{}' frontmatter cannot be rendered: {error}",
                    entry.uri
                ),
                None,
            )
        })?;
    let files = entry
        .files
        .iter()
        .map(|file| SkillResource::new(file.uri.clone(), file.digest.clone(), file.size))
        .collect();
    Ok(Skill::new(
        entry.uri.clone(),
        frontmatter,
        SkillResources::Files(files),
    ))
}

/// Capabilities the listener advertises: tools + resources (spec: the server
/// hosts tool and resource consumer routes). Each configured opt-in extension
/// is declared alongside the others: a skills catalog adds SEP-2640 with
/// `directoryRead: false` (the catalog serves file reads through
/// `resources/read`, not `resources/directory/read`), and a `tasks` block adds
/// SEP-2663 (`io.modelcontextprotocol/tasks`) with empty settings — the
/// advertised capability carries no settings (the empty object is the wire
/// contract); the TTL, poll interval, and live-task cap are
/// `McpServerConfig` knobs, not capability settings.
fn capabilities(skills: bool, tasks: bool) -> ServerCapabilities {
    let mut capabilities = ServerCapabilities::default();
    capabilities.tools = Some(ToolsCapability::default());
    capabilities.resources = Some(ResourcesCapability::default());
    let mut extensions: Vec<(String, serde_json::Map<String, serde_json::Value>)> = Vec::new();
    if skills {
        let mut settings = serde_json::Map::new();
        settings.insert("directoryRead".to_owned(), serde_json::Value::Bool(false));
        extensions.push((SKILLS_EXTENSION_ID.to_owned(), settings));
    }
    if tasks {
        extensions.push((TASKS_EXTENSION_ID.to_owned(), serde_json::Map::new()));
    }
    // Both keys coexist: build the entry list and install it once, never
    // replace one extension with the other.
    if !extensions.is_empty() {
        capabilities.extensions = Some(ExtensionCapabilities::from_iter(extensions));
    }
    capabilities
}

/// Build the axum service mounted by `McpServerRegistry::get_or_spawn`:
/// the rmcp Streamable-HTTP service over [`McpServerAdapter`], stateless
/// (`NeverSessionManager`, `legacy_session_mode(false)` — `initialize` routes
/// to the adapter and receives fail-closed answers: non-`2026-07-28` offers
/// get `-32022` (`UnsupportedProtocolVersionError` naming the baseline), and
/// the baseline gets the server info; there are no sessions,
/// `Mcp-Session-Id`, or fallback-to-server-default path), plain-JSON replies,
/// plus the rejection warn layer. The registries, security book, skills
/// catalog, tasks state, bind identity, resolved local address, operator
/// `allowed_hosts`, and the bind's dispatch timeout are the inputs the adapter
/// and transport are built from.
#[allow(clippy::too_many_arguments)] // flat parameter list mirrors the listener's config surface
pub(crate) fn mcp_router(
    tools: Arc<McpToolRegistry>,
    resources: Arc<McpResourceRegistry>,
    security: Arc<McpBindSecurity>,
    skills: Option<Arc<McpSkillCatalog>>,
    tasks: Option<Arc<TasksState>>,
    bind: &str,
    local_addr: SocketAddr,
    allowed_hosts: Option<Vec<String>>,
    dispatch_timeout: Duration,
) -> axum::Router {
    let adapter = McpServerAdapter {
        tools,
        resources,
        security,
        skills,
        tasks,
        dispatch_timeout,
        // The servers-map name is not visible at the shared-listener layer
        // (one bind may host many named servers), so the identity comes from
        // the config field that identifies the listener: its resolved bind
        // address (the ephemeral port, not a literal `:0`).
        identity_name: format!("camel-mcp@{local_addr}"),
    };
    let service = StreamableHttpService::new(
        move || Ok(adapter.clone()),
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_json_response(true)
            .with_legacy_session_mode(false)
            // rmcp's DNS-rebinding guard defaults to 127.0.0.1/localhost
            // only; add the operator's allowlist (or, by default, the bind
            // host) on top of those loopback defaults so a non-loopback bind
            // is reachable without silently dropping the guard.
            .with_allowed_hosts(resolved_allowed_hosts(allowed_hosts, bind)),
    );
    axum::Router::new()
        .route("/mcp", axum::routing::any_service(service))
        .layer(axum::middleware::from_fn(warn_protocol_rejections))
}

/// Resolve the `Host` authorities rmcp's DNS-rebinding guard accepts.
///
/// Always a superset of rmcp's loopback defaults (`localhost`, `127.0.0.1`,
/// `::1`) so loopback clients keep working. With no operator list, only the
/// bind host is added on top of the defaults (preserving the `127.0.0.x`
/// test convention); with an operator list, that list is added instead, so
/// LAN IPs / DNS names must be named explicitly (ADR-0033 explicit choice).
fn resolved_allowed_hosts(operator: Option<Vec<String>>, bind: &str) -> Vec<String> {
    let mut allowed: Vec<String> = RMCP_DEFAULT_ALLOWED_HOSTS
        .iter()
        .map(|host| (*host).to_owned())
        .collect();
    match operator {
        Some(hosts) => allowed.extend(hosts),
        None => allowed.push(bind_host(bind).to_owned()),
    }
    allowed
}

/// Axum layer: emit exactly one `warn!` per `-32022` rejection, naming the
/// peer (from `ConnectInfo`) and the rejected version (from the error's
/// `data.requested`). Non-JSON replies (SSE streams) pass through untouched;
/// the layer never alters status or body.
///
/// Replies known to exceed [`MAX_INSPECTED_BODY_BYTES`] are never buffered:
/// a `-32022` rejection is always a small JSON reply, so a large reply is
/// passed through byte-for-byte rather than truncated.
// `#[doc(hidden)]` — test-widened pub item (repo convention:
// `camel-api/src/datasource.rs`): not part of the component's public
// contract, only its protocol tests mount the layer directly.
#[doc(hidden)]
pub async fn warn_protocol_rejections(request: Request, next: Next) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.to_string())
        .unwrap_or_else(|| "unknown".to_owned());
    let response = next.run(request).await;
    let is_json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if !is_json || reply_exceeds_inspect_cap(&response) {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let bytes = match axum::body::to_bytes(body, MAX_INSPECTED_BODY_BYTES).await {
        Ok(bytes) => bytes,
        // Never ship a truncated body: a collection failure (including a
        // size hint that lied about its upper bound) becomes a 500 rather
        // than a corrupted reply.
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to buffer MCP reply: {err}"),
            )
                .into_response();
        }
    };
    if let Some(value) = serde_json::from_slice::<serde_json::Value>(&bytes).ok()
        && is_unsupported_protocol_version(&value)
    {
        let requested = value["error"]["data"]["requested"]
            .as_str()
            .unwrap_or("unknown");
        tracing::warn!(
            "MCP request rejected: unsupported protocol version {requested} (peer {peer})"
        );
    }
    // The buffered body replaces the stream; keep `Content-Length` consistent
    // with the bytes actually shipped (absent for rmcp replies, where the
    // header is added by the transport anyway).
    parts
        .headers
        .insert(CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    Response::from_parts(parts, Body::from(bytes))
}

/// True when a JSON reply is known to exceed the inspect cap — from an
/// explicit `Content-Length` header or the body's own size hint (rmcp bodies
/// are exact-sized, so the hint is authoritative). Such replies skip
/// inspection rather than being buffered.
fn reply_exceeds_inspect_cap(response: &Response) -> bool {
    let declared = response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let hinted = response.body().size_hint().upper();
    declared.is_some_and(|length| length > MAX_INSPECTED_BODY_BYTES as u64)
        || hinted.is_some_and(|upper| upper > MAX_INSPECTED_BODY_BYTES as u64)
}

/// True when the JSON body is a JSON-RPC `-32022` error reply.
fn is_unsupported_protocol_version(body: &serde_json::Value) -> bool {
    body.get("error")
        .and_then(|error| error.get("code"))
        .and_then(serde_json::Value::as_i64)
        == Some(UNSUPPORTED_PROTOCOL_VERSION_CODE)
}

/// Host part of a `host:port` bind (IPv6 brackets handled); the bind itself
/// when no port separator is present.
fn bind_host(bind: &str) -> &str {
    if let Some(rest) = bind.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    bind.rsplit_once(':').map_or(bind, |(host, _)| host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::McpResource;
    use base64::prelude::BASE64_STANDARD;
    use camel_api::security_policy::CredentialSource;
    use camel_auth::ScopePolicy;

    fn resource(uri: &str, content: &[u8], mime_type: &str) -> McpResource {
        McpResource {
            uri: uri.to_owned(),
            content: content.to_vec(),
            mime_type: mime_type.to_owned(),
        }
    }

    /// Extract the text payload, panicking when the contents are a blob.
    fn expect_text(contents: ResourceContents) -> String {
        match contents {
            ResourceContents::TextResourceContents { text, .. } => text,
            other => panic!("expected text resource contents, got {other:?}"),
        }
    }

    /// Extract the blob payload (base64-decoded), panicking when the contents
    /// are text.
    fn expect_blob(contents: ResourceContents) -> Vec<u8> {
        match contents {
            ResourceContents::BlobResourceContents { blob, .. } => {
                BASE64_STANDARD.decode(blob).unwrap()
            }
            other => panic!("expected blob resource contents, got {other:?}"),
        }
    }

    #[test]
    fn resource_contents_valid_utf8_text_is_text() {
        for (mime, text) in [("text/plain", "hello, mcp"), ("text/markdown", "# doc")] {
            let contents = resource_contents(resource("file:///doc.txt", text.as_bytes(), mime));
            assert_eq!(expect_text(contents), text);
        }
    }

    #[test]
    fn resource_contents_invalid_utf8_textual_falls_back_to_blob() {
        let original = b"\xff\xfe{garbage}";
        let contents =
            resource_contents(resource("file:///data.json", original, "application/json"));
        assert_eq!(expect_blob(contents), original.as_slice());
    }

    #[test]
    fn resource_contents_binary_mime_is_blob() {
        let original = b"\x89PNG\r\n\x1a\n";
        let contents = resource_contents(resource("file:///logo.png", original, "image/png"));
        assert_eq!(expect_blob(contents), original.as_slice());
    }

    #[test]
    fn resource_contents_mime_matching_is_case_insensitive() {
        for (mime, text) in [
            ("TEXT/PLAIN; charset=utf-8", "hello"),
            ("Application/JSON", r#"{"ok": true}"#),
            ("Text/Markdown; charset=utf-8", "# hi"),
        ] {
            let contents = resource_contents(resource("file:///case.txt", text.as_bytes(), mime));
            assert_eq!(expect_text(contents), text);
        }
    }

    /// Validate `argument` against `schema` and report acceptance.
    fn validation_accepts(schema: &serde_json::Value, argument: &str) -> bool {
        validate_arguments("tool", schema, &serde_json::json!(argument)).is_ok()
    }

    #[test]
    fn validate_arguments_internal_ref_works() {
        let schema = serde_json::json!({
            "$defs": { "identifier": { "type": "string" } },
            "$ref": "#/$defs/identifier"
        });
        validate_arguments("tool", &schema, &serde_json::json!("abc"))
            .expect("same-document $ref must resolve");
    }

    #[test]
    fn validate_arguments_external_ref_rejected() {
        let schema = serde_json::json!({ "$ref": "defs.json#/$defs/x" });
        let error = validate_arguments("tool", &schema, &serde_json::json!("abc"))
            .expect_err("external $ref must be rejected");
        assert!(
            error.message.contains("defs.json"),
            "message must name the rejected reference: {}",
            error.message
        );
        assert!(
            error.message.contains("rejected"),
            "message must say the reference was rejected: {}",
            error.message
        );
    }

    #[test]
    fn validate_arguments_violation_shape_is_keyword_and_redacted_path() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": { "name": { "type": "string" } },
            "required": ["name"]
        });
        let error = validate_arguments("tool", &schema, &serde_json::json!({}))
            .expect_err("missing required property must be rejected");
        assert_eq!(
            error.message,
            "tool 'tool' arguments failed input schema validation"
        );
        let violations = error
            .data
            .as_ref()
            .and_then(|data| data.get("violations"))
            .and_then(serde_json::Value::as_array)
            .expect("violations array");
        assert_eq!(violations, &vec![serde_json::json!("required at ")]);
    }

    #[test]
    fn format_default_absent_schema_is_annotation() {
        let schema = serde_json::json!({ "type": "string", "format": "email" });
        assert!(
            validation_accepts(&schema, "not-an-email"),
            "without $schema the 2020-12 default treats format as an annotation"
        );
    }

    #[test]
    fn format_default_2020_12_is_annotation() {
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "string",
            "format": "email"
        });
        assert!(
            validation_accepts(&schema, "not-an-email"),
            "2020-12 leaves format as an annotation"
        );
    }

    #[test]
    fn format_default_draft07_enforces() {
        let schema = serde_json::json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "type": "string",
            "format": "email"
        });
        assert!(
            !validation_accepts(&schema, "not-an-email"),
            "draft-07 asserts formats"
        );
    }

    #[test]
    fn format_default_bundled_format_assertion_enforces() {
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/meta/format-assertion",
            "type": "string",
            "format": "ipv4"
        });
        assert!(
            !validation_accepts(&schema, "not-an-ipv4"),
            "the format-assertion vocabulary asserts formats despite 2020-12"
        );
    }

    #[test]
    fn format_default_mixed_draft_inline_resources_match_native() {
        // Pin the native default: the embedded resource declares draft-07, but
        // upstream derives format handling from the root dialect (2020-12), so
        // the embedded `format` stays an annotation and the argument is
        // accepted. Observed against the pre-migration validator; direction
        // must stay identical across the migration.
        let schema = serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$ref": "#/$defs/legacy",
            "$defs": {
                "legacy": {
                    "$id": "https://example.com/legacy",
                    "$schema": "http://json-schema.org/draft-07/schema#",
                    "type": "string",
                    "format": "email"
                }
            }
        });
        assert!(
            validation_accepts(&schema, "not-an-email"),
            "mixed-draft inline resource keeps the root dialect's format annotation"
        );
    }

    fn public_plan() -> RouteSecurityPlan {
        RouteSecurityPlan {
            access_mode: AccessMode::Public,
            provider_ref: None,
            transport: TransportId::Mcp,
            credential_sources: vec![],
            audience_binding: None,
        }
    }

    fn test_adapter(security: Arc<McpBindSecurity>) -> McpServerAdapter {
        McpServerAdapter {
            tools: Arc::new(McpToolRegistry::new(8)),
            resources: Arc::new(McpResourceRegistry::new(8)),
            security,
            skills: None,
            tasks: None,
            dispatch_timeout: Duration::from_secs(crate::config::DEFAULT_DISPATCH_TIMEOUT_SECS),
            identity_name: "catalog-test".to_owned(),
        }
    }

    // ── Tasks creation path (Task 1.4 review) ────────────────────────────

    /// The creation path drains stale owner bindings even when the client
    /// never polls: a create-only workload must not accumulate entries for
    /// the listener's lifetime.
    #[tokio::test(start_paused = true)]
    async fn task_creation_drains_stale_owner_bindings() {
        let config = crate::config::McpTasksConfig {
            tools: vec!["echo".to_owned()],
            ttl_ms: 60_000,
            poll_interval_ms: 10,
            max_live_tasks: 4,
        };
        let state = Arc::new(TasksState::new(&config));
        let adapter = McpServerAdapter::test_fixture(
            Arc::new(McpBindSecurity::new()),
            Some(Arc::clone(&state)),
        );

        // A live task (its binding must survive) and a task the manager has
        // already evicted (its binding is stale).
        let (_live_reply, live_rx) = oneshot::channel::<McpToolResult>();
        let live = state.manager.spawn(
            TaskOptions::new()
                .with_ttl_ms(60_000)
                .with_poll_interval_ms(10),
            move |ctx| {
                Box::pin(run_tool_task(
                    ctx,
                    live_rx,
                    Duration::from_millis(60_000),
                    "live".to_owned(),
                ))
            },
        );
        let (_evicted_reply, evicted_rx) = oneshot::channel::<McpToolResult>();
        let evicted = state.manager.spawn(
            TaskOptions::new().with_ttl_ms(0).with_poll_interval_ms(10),
            move |ctx| {
                Box::pin(run_tool_task(
                    ctx,
                    evicted_rx,
                    Duration::from_millis(60_000),
                    "evicted".to_owned(),
                ))
            },
        );
        for (task_id, route_id) in [
            (&live.task_id, "route-live"),
            (&evicted.task_id, "route-evicted"),
        ] {
            state
                .owners
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    task_id.clone(),
                    TaskOwner {
                        route_id: route_id.to_owned(),
                        principal_tag: None,
                        planned: false,
                    },
                );
        }

        // Two bindings sit below the two-bindings-per-cap watermark, so lower
        // it to the map's size: this test drives the creation-path drain.
        state.drain_watermark.store(2, Ordering::Relaxed);

        let (sender, mut receiver) = mpsc::channel(4);
        let entry = ToolEntry {
            sender,
            input_schema: serde_json::json!({ "type": "object" }),
            route_id: "route-created".to_owned(),
            plan: None,
            metadata: Default::default(),
            ready: std::sync::atomic::AtomicBool::new(true),
            owner: std::sync::Weak::new(),
        };
        let response = adapter
            .call_tool_task(
                &state,
                entry,
                "echo".to_owned(),
                serde_json::json!({}),
                http::HeaderMap::new(),
                None,
            )
            .await
            .expect("task creation must succeed below the cap");
        let CallToolResponse::Task(created) = response else {
            panic!("a task-mode call must answer with a task handle");
        };
        // Hold the invocation so the runner keeps awaiting its reply.
        let _invocation = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .expect("the route must receive the invocation within 5s")
            .expect("the route must receive the invocation");

        let owners = state
            .owners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(
            owners.contains_key(&created.task.task_id),
            "the created task's binding must be recorded"
        );
        assert!(
            owners.contains_key(&live.task_id),
            "a live task's binding must survive the creation-path drain"
        );
        assert!(
            !owners.contains_key(&evicted.task_id),
            "an evicted task's binding must be drained on creation"
        );
    }

    // ── Tasks extension advertisement (Task 1.2) ─────────────────────────

    #[test]
    fn capabilities_tasks_off_by_default() {
        let capabilities = capabilities(false, false);
        assert!(
            capabilities.extensions.is_none(),
            "no opt-in extension may be advertised without config"
        );
    }

    #[test]
    fn capabilities_tasks_entry_when_configured() {
        let capabilities = capabilities(false, true);
        let extensions = capabilities.extensions.expect("extensions map");
        let tasks = extensions
            .get("io.modelcontextprotocol/tasks")
            .expect("tasks extension entry under its wire key");
        assert!(tasks.is_empty(), "tasks extension settings must be empty");
        assert!(
            !extensions.contains_key(SKILLS_EXTENSION_ID),
            "skills must stay undeclared without a catalog"
        );
    }

    #[test]
    fn capabilities_skills_and_tasks_coexist() {
        let capabilities = capabilities(true, true);
        let extensions = capabilities.extensions.expect("extensions map");
        let skills = extensions
            .get(SKILLS_EXTENSION_ID)
            .expect("skills extension entry");
        assert_eq!(
            skills.get("directoryRead"),
            Some(&serde_json::Value::Bool(false)),
            "skills settings keep directoryRead: false"
        );
        let tasks = extensions
            .get(TASKS_EXTENSION_ID)
            .expect("tasks extension entry");
        assert!(tasks.is_empty(), "tasks extension settings must be empty");
        assert_eq!(extensions.len(), 2, "both extension keys must coexist");
    }

    #[test]
    fn catalog_exchange_carries_request_headers() {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            "authorization",
            "Bearer tok".parse().expect("valid header value"),
        );
        headers.insert("x-trace-id", "t1".parse().expect("valid header value"));

        let exchange = catalog_exchange(&headers);

        assert_eq!(
            exchange.input.header("authorization"),
            Some(&serde_json::json!("Bearer tok"))
        );
        assert_eq!(
            exchange.input.header("x-trace-id"),
            Some(&serde_json::json!("t1"))
        );
    }

    #[test]
    fn catalog_exchange_body_is_empty() {
        let exchange = catalog_exchange(&http::HeaderMap::new());
        assert!(matches!(exchange.input.body, CamelBody::Empty));
    }

    #[tokio::test]
    async fn catalog_entry_without_plan_is_visible() {
        let adapter = test_adapter(Arc::new(McpBindSecurity::new()));
        assert!(
            adapter
                .catalog_entry_visible("r", None, &http::HeaderMap::new())
                .await
        );
    }

    #[tokio::test]
    async fn catalog_entry_with_public_plan_is_visible() {
        let adapter = test_adapter(Arc::new(McpBindSecurity::new()));
        assert!(
            adapter
                .catalog_entry_visible("r", Some(&public_plan()), &http::HeaderMap::new())
                .await
        );
    }

    #[tokio::test]
    async fn catalog_entry_with_authorized_plan_and_no_provider_snapshot_is_hidden() {
        let adapter = test_adapter(Arc::new(McpBindSecurity::new()));
        let plan = RouteSecurityPlan {
            access_mode: AccessMode::Authorized(Arc::new(ScopePolicy::new(
                vec!["secret:read".into()],
                false,
            ))),
            provider_ref: Some("idp".into()),
            transport: TransportId::Mcp,
            credential_sources: vec![CredentialSource::AuthorizationHeader],
            audience_binding: None,
        };
        assert!(
            !adapter
                .catalog_entry_visible("r", Some(&plan), &http::HeaderMap::new())
                .await,
            "an Authorized entry with no provider snapshot must fail closed"
        );
    }
}
