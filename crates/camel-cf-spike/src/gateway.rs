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
use camel_core::route_capability::ExecutionProfile;
use camel_core::{DefaultRouteController, Registry, compile_route_security_plan};
use camel_dsl::SecurityCompileContext;
use futures::future::{self, Either};
use tower::ServiceExt;
use zeroize::Zeroizing;

use crate::egress::{CfBindingComponent, REQUEST_SCOPE_PROPERTY, Upstream};

#[derive(Debug, Clone)]
pub struct GatewayRequest {
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Id of the host's per-request scope, handed to the egress transport
    /// through the exchange so it can reach per-request resources without a
    /// global. `None` for hosts that have none (the native tests).
    pub scope: Option<u64>,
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
    /// Replaces the static-token authenticator built from `credentials`. A
    /// remote authenticator (JWKS fetch, introspection) awaits I/O, so the
    /// gateway keeps authentication cancellable; this is how that is tested.
    pub authenticator: Option<Arc<dyn TokenAuthenticator>>,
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
    /// Methods the route serves; empty means any.
    methods: Vec<String>,
    /// The route's business-error status mapping, as on a native consumer.
    mapping: Option<camel_api::HttpErrorMapping>,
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
        let authenticator: Arc<dyn TokenAuthenticator> = match config.authenticator {
            Some(custom) => custom,
            None => Arc::new(StaticTokenAuthenticator::new(
                NativeCredentialStore::try_new(credentials).map_err(BuildError::Route)?,
            )),
        };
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
            // The host built the authenticator (static tokens, or the
            // configured override), so the host declares what it needs: no
            // capability of the execution profile.
            SecurityCompileContext::new(Some(authenticator), None)
                .with_authenticator_requirements(camel_api::capability::Requirements::none()),
        )
        .map_err(BuildError::Route)?;

        let mut routes = Vec::new();
        for def in definitions {
            let plan = compile_route_security_plan(&def, &providers)
                .map_err(BuildError::Route)?
                .ok_or_else(|| {
                    BuildError::Route(CamelError::RouteError(format!(
                        "route '{}': `from` must be an http: ingress URI",
                        def.route_id()
                    )))
                })?;
            let (path, methods) = ingress_of(def.from_uri()).map_err(BuildError::Route)?;
            let id = def.route_id().to_string();
            let mapping = def.http_error_mapping().cloned();
            // Compilation checks the profile first and raises the typed
            // capability error, which is kept typed here.
            let pipeline = controller
                .compile_route_definition(def)
                .map_err(|e| match e {
                    CamelError::Capability(e) => BuildError::Capability(e),
                    other => BuildError::Route(other),
                })?;
            if let Some(clash) = routes.iter().find(|r: &&GatewayRoute| {
                r.path == path
                    && if r.methods.is_empty() || methods.is_empty() {
                        r.methods.is_empty() && methods.is_empty()
                    } else {
                        r.methods.iter().any(|m| methods.contains(m))
                    }
            }) {
                return Err(BuildError::Route(CamelError::RouteError(format!(
                    "routes '{}' and '{id}' both serve {} {path}",
                    clash.id,
                    if methods.is_empty() {
                        "any method".to_string()
                    } else {
                        methods.join(",")
                    },
                ))));
            }
            routes.push(GatewayRoute {
                id,
                path,
                methods,
                mapping,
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
    /// whole in-flight request (authentication and pipeline alike) is then
    /// dropped, which cancels every await point beneath it.
    pub async fn handle(
        &self,
        request: GatewayRequest,
        cancelled: impl Future<Output = ()>,
    ) -> GatewayResponse {
        let route = match self.route_for(&request) {
            Ok(route) => route,
            Err(response) => return response,
        };
        if request.body.len() > self.max_request_bytes {
            return error_response(413, "payload_too_large", "request body too large");
        }

        let serve = async {
            let mut exchange = exchange_from(&request);
            if let Some(scope) = request.scope {
                exchange.set_property(REQUEST_SCOPE_PROPERTY, scope);
            }
            if let Err(e) = self.authenticate(route, &request, &mut exchange).await {
                return project_error_with(&e, route.mapping.as_ref());
            }
            match route.pipeline.clone().oneshot(exchange).await {
                Ok(out) => response_from(out, route.mapping.as_ref()),
                Err(e) => project_error_with(&e, route.mapping.as_ref()),
            }
        };
        futures::pin_mut!(serve);
        futures::pin_mut!(cancelled);
        match future::select(serve, cancelled).await {
            Either::Left((response, _)) => response,
            Either::Right(((), _dropped_serve)) => {
                error_response(499, "client_closed_request", "client closed request")
            }
        }
    }

    /// Dispatch on path, then method: a route restricted to the request's
    /// method wins, an unrestricted route on the same path is the fallback,
    /// and a path that exists only for other methods is a 405 naming them.
    fn route_for(&self, request: &GatewayRequest) -> Result<&GatewayRoute, GatewayResponse> {
        let on_path: Vec<&GatewayRoute> = self
            .routes
            .iter()
            .filter(|r| r.path == request.path)
            .collect();
        if on_path.is_empty() {
            return Err(error_response(404, "not_found", "no such route"));
        }
        let method = request.method.to_ascii_uppercase();
        on_path
            .iter()
            .find(|r| r.methods.contains(&method))
            .or_else(|| on_path.iter().find(|r| r.methods.is_empty()))
            .copied()
            .ok_or_else(|| {
                let mut allowed: Vec<&str> = on_path
                    .iter()
                    .flat_map(|r| r.methods.iter().map(String::as_str))
                    .collect();
                allowed.sort_unstable();
                allowed.dedup();
                let mut response = error_response(405, "method_not_allowed", "method not allowed");
                response.headers.push(("allow".into(), allowed.join(", ")));
                response
            })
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

/// `http://host/path?httpMethod=GET,POST` -> ("/path", ["GET", "POST"]).
///
/// `httpMethod` is the native consumer's parameter, with one difference: the
/// native consumer takes a single method (and then also matches REST path
/// templates), while this gateway also accepts a comma-separated list, a
/// Worker-only extension. `httpMethodRestrict` is accepted as an alias. No
/// parameter means any method.
///
/// A parameter that is present but names no method (`httpMethod=`, `GET,`)
/// is an error: reading it as "any method" would fail open. Path templates
/// (`/orders/{id}`) are not supported and are rejected rather than matched
/// literally.
fn ingress_of(from: &str) -> Result<(String, Vec<String>), CamelError> {
    let url = url::Url::parse(from)
        .map_err(|e| CamelError::RouteError(format!("ingress URI '{from}': {e}")))?;
    if from
        .split('?')
        .next()
        .is_some_and(|p| p.contains(['{', '}']))
    {
        return Err(CamelError::RouteError(format!(
            "ingress URI '{from}': path templates are not supported by the Worker gateway"
        )));
    }
    let mut methods: Vec<String> = Vec::new();
    for (key, value) in url.query_pairs() {
        if key != "httpMethod" && key != "httpMethodRestrict" {
            continue;
        }
        for entry in value.split(',') {
            let method = entry.trim().to_ascii_uppercase();
            if method.is_empty() {
                return Err(CamelError::RouteError(format!(
                    "ingress URI '{from}': {key} has an empty method"
                )));
            }
            if !methods.contains(&method) {
                methods.push(method);
            }
        }
    }
    Ok((url.path().to_string(), methods))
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

fn response_from(
    mut out: Exchange,
    mapping: Option<&camel_api::HttpErrorMapping>,
) -> GatewayResponse {
    if let Some(err) = out.error.take() {
        return project_error_with(&err, mapping);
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
        camel_api::Body::Empty => (Vec::new(), "text/plain; charset=utf-8"),
        camel_api::Body::Text(s) | camel_api::Body::Xml(s) => {
            (s.clone().into_bytes(), "text/plain; charset=utf-8")
        }
        camel_api::Body::Json(v) => match serde_json::to_vec(v) {
            Ok(bytes) => (bytes, "application/json"),
            Err(e) => {
                return project_error_with(
                    &CamelError::TypeConversionFailed(format!("response json body: {e}")),
                    mapping,
                );
            }
        },
        camel_api::Body::Bytes(b) => (b.to_vec(), "application/octet-stream"),
        // A stream cannot be returned here, and returning an empty 200 would
        // report success for a response nobody produced.
        other => {
            return project_error_with(
                &CamelError::ProcessorError(format!(
                    "response body variant not supported by the Worker gateway: {}",
                    body_variant(other)
                )),
                mapping,
            );
        }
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

fn body_variant(body: &camel_api::Body) -> &'static str {
    match body {
        camel_api::Body::Stream(_) => "stream",
        _ => "unknown",
    }
}

/// Error projection. Business errors, the default kind map and the generic
/// 500 body are the shared `camel-api` contracts; the other arms mirror the
/// native HTTP consumer's `pipeline_error_to_reply` (same statuses, same
/// error codes, `WWW-Authenticate` on 401). Differences from native, on
/// purpose: the catch-all 500 body is the shared JSON
/// `INTERNAL_ERROR_BODY_JSON` where native sends plain text, and 403/503 carry
/// a `text/plain` content type. Only the cfbinding transport failures
/// (502/504) and the open breaker (503) are specific to this host. Causes stay in the
/// diagnostic, which is for the host's log and is never serialized.
pub fn project_error(err: &CamelError) -> GatewayResponse {
    project_error_with(err, None)
}

/// [`project_error`] with the route's `HttpErrorMapping` (explicit code, then
/// explicit kind, then the default kind map), as the native consumer applies
/// it to business errors.
pub fn project_error_with(
    err: &CamelError,
    mapping: Option<&camel_api::HttpErrorMapping>,
) -> GatewayResponse {
    let mut response = project_error_inner(err, mapping);
    response.diagnostic = Some(err.to_string());
    response
}

fn project_error_inner(
    err: &CamelError,
    mapping: Option<&camel_api::HttpErrorMapping>,
) -> GatewayResponse {
    match err.primary() {
        CamelError::Unauthenticated(_) => {
            let mut r = plain_response(401, "Unauthorized");
            r.headers.push(("www-authenticate".into(), "Bearer".into()));
            r
        }
        CamelError::Unauthorized(_) => plain_response(403, "Forbidden"),
        CamelError::AuthProviderUnavailable(_) => {
            error_response(503, "auth_unavailable", "authentication unavailable")
        }
        CamelError::ValidationError(msg) => message_response(400, "validation_error", msg),
        // ADR-0096: a conversion failure is a server fault unless the REST
        // binding seam reclassified it to `ValidationError`.
        CamelError::TypeConversionFailed(msg) => message_response(500, "conversion_failed", msg),
        CamelError::UnsupportedMediaType { consumed, declared } => message_response(
            415,
            "unsupported_media_type",
            &format!("consumed {consumed}, declared {declared}"),
        ),
        CamelError::NotAcceptable { accept, produced } => message_response(
            406,
            "not_acceptable",
            &format!("accept {accept}, produced {produced}"),
        ),
        CamelError::Business { code, kind, .. } => {
            let status = camel_api::http_error_mapping::business_status(mapping, code, kind);
            json_response(
                status,
                &camel_api::error_projection::business_envelope(code, kind).to_string(),
            )
        }
        CamelError::HttpOperationFailed { status_code, .. } if *status_code == 504 => {
            error_response(504, "upstream_timeout", "upstream did not answer in time")
        }
        CamelError::HttpOperationFailed { .. } => {
            error_response(502, "upstream_failure", "upstream failed")
        }
        CamelError::CircuitOpen(_) => error_response(503, "unavailable", "temporarily unavailable"),
        CamelError::ConsumerStopping => plain_response(503, "Service Unavailable"),
        _ => json_response(500, camel_api::error_projection::INTERNAL_ERROR_BODY_JSON),
    }
}

fn plain_response(status: u16, body: &str) -> GatewayResponse {
    GatewayResponse {
        status,
        headers: vec![("content-type".into(), "text/plain; charset=utf-8".into())],
        body: body.as_bytes().to_vec(),
        diagnostic: None,
    }
}

fn json_response(status: u16, body: &str) -> GatewayResponse {
    GatewayResponse {
        status,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.as_bytes().to_vec(),
        diagnostic: None,
    }
}

/// The native consumer's `{"error": code, "message": message}` shape, used for
/// the client-fault and conversion arms.
fn message_response(status: u16, code: &str, message: &str) -> GatewayResponse {
    json_response(
        status,
        &serde_json::json!({ "error": code, "message": message }).to_string(),
    )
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
/// A restricted allowlist: clock, timers and cooperative parallel branches are
/// provided; threads, detached and background tasks, shared and durable
/// state, out-of-process execution, transactions and run-time-chosen targets
/// are not, and a capability added to `camel-api` later stays unavailable
/// until this profile provides it. Per-instance state is not provided either:
/// see [`worker_profile_accepting_instance_state`]. Pre-built processors are
/// accepted only when their lowering classified them; closures, beans and
/// custom languages are rejected, because nothing in this host classifies
/// them. Only `http:` ingress and `cfbinding:` egress are configured, as separate
/// allowlists, so serving `http:` does not allow calling it.
pub fn worker_profile() -> ExecutionProfile {
    ExecutionProfile::single_thread_cooperative()
        .named("worker")
        .with_consumer_schemes(["http"])
        .with_component_schemes([crate::egress::SCHEME])
}

/// The Worker profile for a deployment that knowingly accepts per-isolate
/// state: a rate limit or breaker then counts per isolate, not per
/// deployment. It still provides neither shared nor durable state.
pub fn worker_profile_accepting_instance_state() -> ExecutionProfile {
    worker_profile().accepting_instance_state()
}

#[cfg(test)]
mod tests {
    use super::*;
    use camel_api::{Body, Message};

    fn exchange_with(body: Body) -> Exchange {
        Exchange::new(Message::new(body))
    }

    #[test]
    fn an_empty_body_is_an_empty_response() {
        let r = response_from(exchange_with(Body::Empty), None);
        assert_eq!((r.status, r.body.len()), (200, 0));
    }

    #[test]
    fn a_stream_body_is_rejected_not_returned_as_an_empty_200() {
        let stream = camel_api::StreamBody {
            stream: Arc::new(tokio::sync::Mutex::new(Some(futures::StreamExt::boxed(
                futures::stream::empty(),
            )))),
            metadata: camel_api::StreamMetadata::default(),
        };
        let r = response_from(exchange_with(Body::Stream(stream)), None);
        assert_eq!(r.status, 500);
        assert_eq!(
            String::from_utf8_lossy(&r.body),
            camel_api::error_projection::INTERNAL_ERROR_BODY_JSON
        );
        assert!(
            r.diagnostic
                .as_deref()
                .is_some_and(|d| d.contains("stream")),
            "{:?}",
            r.diagnostic
        );
    }

    #[test]
    fn projection_reuses_the_shared_business_contracts() {
        let business = |kind: &str| {
            project_error(&CamelError::Business {
                code: "C".into(),
                kind: kind.into(),
                message: "SECRET".into(),
                data: None,
            })
        };
        for (kind, status) in [
            ("invalid-argument", 400),
            ("not-found", 404),
            ("conflict", 409),
            ("forbidden", 403),
            ("failed", 500),
            ("anything-else", 500),
        ] {
            let r = business(kind);
            assert_eq!(r.status, status, "{kind}");
            assert_eq!(
                String::from_utf8_lossy(&r.body),
                format!(r#"{{"error":"C","kind":"{kind}"}}"#),
                "{kind}"
            );
        }
        assert!(!String::from_utf8_lossy(&business("conflict").body).contains("SECRET"));
    }

    #[test]
    fn projection_follows_the_native_consumer_for_the_other_arms() {
        let r = project_error(&CamelError::Unauthenticated("x".into()));
        assert_eq!(r.status, 401);
        assert!(
            r.headers
                .iter()
                .any(|(k, v)| k == "www-authenticate" && v == "Bearer")
        );
        assert_eq!(
            project_error(&CamelError::Unauthorized("x".into())).status,
            403
        );
        assert_eq!(
            project_error(&CamelError::ValidationError("x".into())).status,
            400
        );
        // ADR-0096: a conversion failure is a server fault by default.
        assert_eq!(
            project_error(&CamelError::TypeConversionFailed("x".into())).status,
            500
        );
        assert_eq!(project_error(&CamelError::ConsumerStopping).status, 503);
        let internal = project_error(&CamelError::ProcessorError("SECRET".into()));
        assert_eq!(internal.status, 500);
        assert!(!String::from_utf8_lossy(&internal.body).contains("SECRET"));
    }
}
