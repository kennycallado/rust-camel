//! HTTP ingress for compiled Camel routes: request -> authentication ->
//! existing pipeline -> response.
//!
//! This is the Worker-side counterpart of a transport consumer. It owns what a
//! transport owns (route dispatch, credential extraction, kernel
//! authentication, error projection) and nothing else: every step of the
//! route runs in the real compiled pipeline. It has no dependency on the
//! Worker runtime, so the whole path is testable natively.

use std::future::Future;
use std::sync::{Arc, Mutex};

use camel_api::security_policy::{Principal, RouteSecurityPlan};
use camel_api::{BoxProcessor, CamelError, Exchange, Message, NoopPlatformService};
use camel_auth::native_auth::{NativeCredential, NativeCredentialSecret, NativeCredentialStore};
use camel_auth::{
    ProviderEntry, ProviderRegistry, StaticTokenAuthenticator, TokenAuthenticator,
    enforce_dispatch, extract_token_multi, install_carrier, kernel_authenticate,
};
use camel_core::route_capability::{ExecutionProfile, validate_route_capabilities};
use camel_core::{DefaultRouteController, Registry, compile_route_security_plan};
use camel_dsl::SecurityCompileContext;
use futures::future::{self, Either};
use tower::ServiceExt;
use zeroize::Zeroizing;

use crate::egress::{CfBindingComponent, Upstream};

#[derive(Debug, Clone)]
pub struct GatewayRequest {
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Server-side diagnostic (the error's `Display`). It is for the host's
    /// log and is never serialized into the response.
    pub diagnostic: Option<String>,
}

pub struct GatewayConfig<'a> {
    pub routes_yaml: &'a str,
    pub profile: ExecutionProfile,
    pub upstream: Arc<dyn Upstream>,
    /// Bearer token -> principal. Tokens come from operator secrets.
    pub credentials: Vec<(String, Principal)>,
    pub max_request_bytes: usize,
}

#[derive(Debug)]
pub enum BuildError {
    Capability(camel_core::route_capability::CapabilityError),
    Route(CamelError),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Capability(e) => write!(f, "{e}"),
            Self::Route(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BuildError {}

struct GatewayRoute {
    id: String,
    path: String,
    method: Option<String>,
    plan: RouteSecurityPlan,
    pipeline: BoxProcessor,
}

pub struct Gateway {
    routes: Vec<GatewayRoute>,
    providers: Arc<ProviderRegistry>,
    max_request_bytes: usize,
}

impl Gateway {
    pub fn build(config: GatewayConfig<'_>) -> Result<Self, BuildError> {
        let credentials = config
            .credentials
            .into_iter()
            .map(|(token, principal)| NativeCredential {
                secret: NativeCredentialSecret::Plaintext {
                    value: Zeroizing::new(token),
                },
                principal,
            })
            .collect();
        let authenticator: Arc<dyn TokenAuthenticator> = Arc::new(StaticTokenAuthenticator::new(
            NativeCredentialStore::try_new(credentials).map_err(BuildError::Route)?,
        ));
        let providers = Arc::new(ProviderRegistry::new());
        providers.register(
            "default",
            ProviderEntry {
                authenticator: Arc::clone(&authenticator),
                audience_binding: None,
            },
        );

        let registry = Arc::new(Mutex::new(Registry::new()));
        registry
            .lock()
            .map_err(|_| {
                BuildError::Route(CamelError::RouteError("component registry poisoned".into()))
            })?
            .register(Arc::new(CfBindingComponent::new(config.upstream)));
        let languages = camel_core::language_registry::from_config(
            &camel_language_api::LanguagesConfig::default(),
        );
        let controller = DefaultRouteController::with_languages(
            registry,
            languages,
            Arc::new(NoopPlatformService::default()),
        )
        .with_execution_profile(config.profile.clone());

        let definitions = camel_dsl::parse_yaml_with_threshold_and_security(
            config.routes_yaml,
            1024 * 1024,
            SecurityCompileContext::new(Some(authenticator), None),
        )
        .map_err(BuildError::Route)?;

        let mut routes = Vec::new();
        for def in definitions {
            validate_route_capabilities(&def, &config.profile).map_err(BuildError::Capability)?;
            let plan = compile_route_security_plan(&def, &providers)
                .map_err(BuildError::Route)?
                .ok_or_else(|| {
                    BuildError::Route(CamelError::RouteError(format!(
                        "route '{}': `from` must be an http: ingress URI",
                        def.route_id()
                    )))
                })?;
            let (path, method) = ingress_of(def.from_uri()).map_err(BuildError::Route)?;
            let id = def.route_id().to_string();
            let pipeline = controller
                .compile_route_definition(def)
                .map_err(BuildError::Route)?;
            routes.push(GatewayRoute {
                id,
                path,
                method,
                plan,
                pipeline,
            });
        }
        Ok(Self {
            routes,
            providers,
            max_request_bytes: config.max_request_bytes,
        })
    }

    pub fn route_ids(&self) -> Vec<&str> {
        self.routes.iter().map(|r| r.id.as_str()).collect()
    }

    /// Serve one request. `cancelled` resolves when the caller goes away; the
    /// in-flight pipeline future is then dropped, which cancels every await
    /// point beneath it.
    pub async fn handle(
        &self,
        request: GatewayRequest,
        cancelled: impl Future<Output = ()>,
    ) -> GatewayResponse {
        let Some(route) = self.routes.iter().find(|r| r.path == request.path) else {
            return error_response(404, "not_found", "no such route");
        };
        if route
            .method
            .as_deref()
            .is_some_and(|m| !m.eq_ignore_ascii_case(&request.method))
        {
            return error_response(405, "method_not_allowed", "method not allowed");
        }
        if request.body.len() > self.max_request_bytes {
            return error_response(413, "payload_too_large", "request body too large");
        }

        let mut exchange = exchange_from(&request);
        if let Err(e) = self.authenticate(route, &request, &mut exchange).await {
            return project_error(&e);
        }

        let run = route.pipeline.clone().oneshot(exchange);
        futures::pin_mut!(run);
        futures::pin_mut!(cancelled);
        match future::select(run, cancelled).await {
            Either::Left((Ok(out), _)) => response_from(out),
            Either::Left((Err(e), _)) => project_error(&e),
            Either::Right(((), _dropped_run)) => {
                error_response(499, "client_closed_request", "client closed request")
            }
        }
    }

    async fn authenticate(
        &self,
        route: &GatewayRoute,
        request: &GatewayRequest,
        exchange: &mut Exchange,
    ) -> Result<(), CamelError> {
        use camel_api::security_policy::AccessMode;
        if matches!(route.plan.access_mode, AccessMode::Public) {
            return Ok(());
        }
        let mut headers = http::HeaderMap::new();
        for (k, v) in &request.headers {
            if let (Ok(name), Ok(value)) = (
                http::HeaderName::from_bytes(k.as_bytes()),
                http::HeaderValue::from_str(v),
            ) {
                headers.append(name, value);
            }
        }
        let uri: http::Uri = match &request.query {
            Some(q) => format!("{}?{q}", request.path),
            None => request.path.clone(),
        }
        .parse()
        .map_err(|_| CamelError::Unauthenticated("unparseable request target".into()))?;
        let extracted = extract_token_multi(&headers, &uri, &route.plan.credential_sources)
            .ok_or_else(|| {
                CamelError::Unauthenticated("no credential found in any source".into())
            })?;
        let principal = kernel_authenticate(&route.plan, &self.providers, &extracted).await?;
        install_carrier(exchange, &principal);
        enforce_dispatch(&route.plan, exchange)
    }
}

/// `http://host/path?httpMethodRestrict=POST` -> ("/path", Some("POST")).
fn ingress_of(from: &str) -> Result<(String, Option<String>), CamelError> {
    let url = url::Url::parse(from)
        .map_err(|e| CamelError::RouteError(format!("ingress URI '{from}': {e}")))?;
    let method = url
        .query_pairs()
        .find(|(k, _)| k == "httpMethodRestrict")
        .map(|(_, v)| v.to_string());
    Ok((url.path().to_string(), method))
}

/// Request data enters the exchange as untrusted data (ADR-0032): `Camel*`
/// headers are control headers and a client may not set them, and the
/// credential does not become an exchange header.
fn exchange_from(request: &GatewayRequest) -> Exchange {
    let body = match String::from_utf8(request.body.clone()) {
        Ok(text) => camel_api::Body::Text(text),
        Err(e) => camel_api::Body::Bytes(e.into_bytes().into()),
    };
    let mut message = Message::new(body);
    for (k, v) in &request.headers {
        let lower = k.to_ascii_lowercase();
        if lower.starts_with("camel") || lower == "authorization" || lower == "cookie" {
            continue;
        }
        message.set_header(k.clone(), v.clone());
    }
    message.set_header("CamelHttpMethod", request.method.clone());
    message.set_header("CamelHttpPath", request.path.clone());
    Exchange::new(message)
}

fn response_from(mut out: Exchange) -> GatewayResponse {
    if let Some(err) = out.error.take() {
        return project_error(&err);
    }
    let status = out
        .input
        .header("CamelHttpResponseCode")
        .and_then(|v| v.as_u64())
        .filter(|s| (200..600).contains(s))
        .map_or(200, |s| s as u16);
    let content_type = out
        .input
        .header_ic("content-type")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let (body, default_ct) = match &out.input.body {
        camel_api::Body::Text(s) | camel_api::Body::Xml(s) => {
            (s.clone().into_bytes(), "text/plain; charset=utf-8")
        }
        camel_api::Body::Json(v) => (
            serde_json::to_vec(v).unwrap_or_default(),
            "application/json",
        ),
        camel_api::Body::Bytes(b) => (b.to_vec(), "application/octet-stream"),
        _ => (Vec::new(), "text/plain; charset=utf-8"),
    };
    GatewayResponse {
        status,
        headers: vec![(
            "content-type".into(),
            content_type.unwrap_or_else(|| default_ct.into()),
        )],
        body,
        diagnostic: None,
    }
}

/// Error projection: a stable code and a generic message only. Messages and
/// causes stay in server logs; upstream bodies and internal detail never reach
/// the client.
pub fn project_error(err: &CamelError) -> GatewayResponse {
    let mut response = project_error_inner(err);
    response.diagnostic = Some(err.to_string());
    response
}

fn project_error_inner(err: &CamelError) -> GatewayResponse {
    match err {
        CamelError::Unauthenticated(_) => {
            error_response(401, "unauthenticated", "authentication required")
        }
        CamelError::Unauthorized(_) => error_response(403, "forbidden", "not permitted"),
        CamelError::AuthProviderUnavailable(_) => {
            error_response(503, "auth_unavailable", "authentication unavailable")
        }
        CamelError::ValidationError(_) => {
            error_response(400, "validation_failed", "request failed validation")
        }
        CamelError::TypeConversionFailed(_) => {
            error_response(400, "bad_request", "request body could not be interpreted")
        }
        CamelError::Business { code, kind, .. } => {
            let status = match kind.as_str() {
                "validation" => 422,
                "conflict" => 409,
                "not_found" => 404,
                _ => 400,
            };
            error_response(status, code, "request rejected")
        }
        CamelError::HttpOperationFailed { status_code, .. } if *status_code == 504 => {
            error_response(504, "upstream_timeout", "upstream did not answer in time")
        }
        CamelError::HttpOperationFailed { .. } => {
            error_response(502, "upstream_failure", "upstream failed")
        }
        CamelError::CircuitOpen(_) => error_response(503, "unavailable", "temporarily unavailable"),
        CamelError::ConsumerStopping => error_response(503, "cancelled", "request cancelled"),
        _ => error_response(500, "internal_error", "internal error"),
    }
}

fn error_response(status: u16, code: &str, message: &str) -> GatewayResponse {
    GatewayResponse {
        status,
        headers: vec![("content-type".into(), "application/json".into())],
        body: serde_json::to_vec(&serde_json::json!({
            "error": { "code": code, "message": message }
        }))
        .unwrap_or_default(),
        diagnostic: None,
    }
}

/// The execution profile of the Worker host.
///
/// Provides: clock, timers, cooperative parallel branches. Does not provide:
/// threads, detached or background tasks, durable shared state,
/// out-of-process execution, transactions, run-time-chosen targets.
/// Only `cfbinding:` endpoints are configured.
///
/// `OpaqueStep` is accepted because every route here is authored in YAML, and
/// the declarative lowering is the only source of pre-built processors
/// (set_body literals, marshal/unmarshal, content negotiation, stream cache,
/// body conversion). A Rust-built route with closures would NOT be accepted by
/// a host that left `OpaqueStep` unavailable. Those lowered processors are not
/// individually classified: see REPORT-PHASE-2.
pub fn worker_profile() -> ExecutionProfile {
    ExecutionProfile::single_thread_cooperative()
        .named("worker")
        .with(camel_core::route_capability::Capability::OpaqueStep)
        .with_component_schemes([crate::egress::SCHEME])
}
