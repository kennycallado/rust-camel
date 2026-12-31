//! Route security-plan compilation — moved out of
//! [`route_compiler_ext`](super::route_compiler_ext) per the 1k-line rule
//! (bd rc-ivro). Classifies a route's transport, resolves its security
//! provider, and builds the [`RouteSecurityPlan`] the security gate
//! enforces. Classification is fail-closed: a route declaring any security
//! never downgrades to `Public`; a route declaring nothing classifies
//! `Public`. Wrapper delegates (`master:<lock>:<delegate>`) classify by their
//! effective consumer: the wrapper adds no transport policy, nested chains and
//! over-depth chains are rejected with route-naming errors, and a secured
//! non-server delegate is rejected (unsecured non-server delegates compile no
//! plan). Rejected wrapper shapes are never classified as non-server
//! delegates.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use camel_api::security_policy::{
    AccessMode, AudienceBinding, CredentialSource, RouteSecurityPlan, TransportId,
};
use camel_api::{BoxProcessor, CamelError, Exchange};
use camel_auth::{ProviderEntry, ProviderRegistry};
use tower::{Layer, Service};

use crate::lifecycle::application::route_definition::RouteDefinition;

/// Canonical server-scheme classifier — the ONE place a `from` URI scheme
/// maps to a [`TransportId`] (rc-xmsf). Plan compilation and every
/// transport-set question derive from this; adding a server scheme means
/// editing this match only. The bind gate (`bind_key_from_uri` in
/// `route_controller_trait.rs`) deliberately does NOT use this set — see
/// its comment.
fn scheme_transport(uri: &str) -> Option<TransportId> {
    let scheme = uri
        .split([':', '?'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match scheme.as_str() {
        "http" | "https" => Some(TransportId::Http),
        "ws" | "wss" => Some(TransportId::Ws),
        "grpc" => Some(TransportId::Grpc),
        "mcp" => Some(TransportId::Mcp),
        "wasm" => Some(TransportId::Wasm),
        _ => None,
    }
}

/// Map a route's `from` URI scheme to a [`TransportId`].
///
/// Wrapper delegates (`master:<lock>:<delegate>`) classify by their effective
/// consumer so the pipeline `SecurityPolicyLayer`'s `AuthContext.transport`
/// matches the delegate transport. Server transports (`http`, `ws`, `grpc`,
/// `mcp`, `wasm`) map to their canonical transport id. Non-server schemes
/// (e.g. `timer`, `mock`) have no transport semantics and fall back to `Http`,
/// matching the pre-kernel hardcoded default in `SecurityPolicyLayer`.
pub(crate) fn transport_from_uri(uri: &str) -> TransportId {
    scheme_transport(effective_consumer_uri(uri)).unwrap_or(TransportId::Http)
}

/// Wrapper (delegating) consumer schemes: the component's consumer forwards
/// consumption to a nested delegate URI carried inside the `from` URI, so the
/// route's EFFECTIVE consumer is the delegate's.
///
/// `master` is the repo's only such component —
/// `master:<lock-name>:<delegate-uri>`, parsed by
/// `MasterUriConfig::parse` (`camel-master/src/config.rs`). Add a scheme here
/// when a component starts a nested consumer on a delegate URI (the parse
/// shape must then also be extended below).
const WRAPPER_SCHEMES: [&str; 1] = ["master"];

/// Maximum wrapper nesting (`master:a:master:b:http://…`). A chain deeper than
/// this stays wrapped so a pathological URI terminates: plan compilation
/// rejects it with a route-naming error, while the strict terminal-scheme
/// helpers (`route_is_http_consumer`, `bind_key_from_uri`) classify the
/// remaining wrapper as non-HTTP / non-listener (fail-closed).
const MAX_WRAPPER_DEPTH: usize = 8;

/// Rejection message for a wrapper chain with more than one wrapper layer.
pub(crate) const NESTED_WRAPPER_REJECTION: &str = "nested wrapper chains are not supported";

/// Rejection message for a wrapped non-server route that declares security.
pub(crate) const WRAPPED_NON_SERVER_SECURITY_REJECTION: &str =
    "security declaration requires a server delegate transport";

/// Rejection message for a `master:` raw URI whose wrapper shape is invalid.
pub(crate) const MALFORMED_WRAPPER_REJECTION: &str =
    "malformed wrapper URI; expected master:<lock>:<delegate>";

/// Strip ONE wrapper layer, returning the delegate URI.
///
/// Mirrors `MasterUriConfig::parse` (`camel-master/src/config.rs`):
/// `splitn(3, ':')` — wrapper scheme, wrapper argument (the lock name), then
/// the delegate URI verbatim (which may itself be wrapped, or contain `:` in
/// its authority). A malformed wrapper URI (`master:lock` with no delegate,
/// empty args) does NOT unwrap: it stays whatever the wrapper scheme is.
fn unwrap_delegate_uri(uri: &str) -> Option<&str> {
    let mut parts = uri.splitn(3, ':');
    let scheme = parts.next()?;
    if !WRAPPER_SCHEMES.contains(&scheme) {
        return None;
    }
    let wrapper_arg = parts.next()?;
    let delegate = parts.next()?;
    if wrapper_arg.is_empty() || delegate.is_empty() {
        return None;
    }
    Some(delegate)
}

/// Resolve the route's EFFECTIVE consumer URI by unwrapping delegating wrapper
/// layers (`master:<lock>:http://…` → `http://…`).
///
/// Termination is the [`MAX_WRAPPER_DEPTH`] bound (the cycle guard): each
/// layer strips its own prefix; a chain still wrapped at the bound returns
/// the remaining wrapper URI (plan compilation rejects it with a route-naming
/// error, and strict terminal-scheme helpers treat it as non-HTTP /
/// non-listener, fail-closed) instead of recursing forever. Anything not a
/// recognised wrapper is terminal and returned verbatim.
pub(crate) fn effective_consumer_uri(uri: &str) -> &str {
    let mut current = uri;
    for _ in 0..MAX_WRAPPER_DEPTH {
        let Some(delegate) = unwrap_delegate_uri(current) else {
            break;
        };
        current = delegate;
    }
    current
}

/// `true` when the route's EFFECTIVE consumer IS the HTTP transport
/// (`http`/`https` scheme — the camel-http component, plain and rest-lowered
/// routes alike).
///
/// This is the compile-time reply-ownership signal (business-error-model,
/// bd rc-c3vds): that component's consumer finalizes every reply of its route
/// through `pipeline_error_to_reply`, so the route's unmatched-propagate
/// record is transport-owned and the resolved error handler logs DEBUG only.
///
/// Wrapper consumers (`master:<lock>:http://…`) delegate consumption to the
/// nested URI, so classification unwraps to the EFFECTIVE consumer — otherwise
/// such a route replies through the HTTP finalizer while the handler still
/// logs its own WARN (double record). Deliberately a STRICT terminal scheme
/// check — NOT [`transport_from_uri`], whose `Http` fallback would misclassify
/// every non-server consumer (`timer`, `seda`, `direct`, …) as reply-owned;
/// unknown or non-HTTP terminal schemes stay non-HTTP.
pub(crate) fn route_is_http_consumer(uri: &str) -> bool {
    matches!(
        scheme_transport(effective_consumer_uri(uri)),
        Some(TransportId::Http)
    )
}

/// Consumer-backed server schemes that receive a [`RouteSecurityPlan`].
/// Everything else (`timer:`, `direct:`, `mock:`, …) is not a server
/// consumer and gets no plan.
fn consumer_transport_from_uri(uri: &str) -> Option<TransportId> {
    scheme_transport(uri)
}

fn transport_name(transport: TransportId) -> &'static str {
    match transport {
        TransportId::Http => "http",
        TransportId::Ws => "ws",
        TransportId::Grpc => "grpc",
        TransportId::Mcp => "mcp",
        TransportId::Wasm => "wasm",
    }
}

/// Credential-source capability per transport.
///
/// - Http allows all four sources.
/// - Ws/Mcp allow `AuthorizationHeader`/`Header`/`Cookie` (no `QueryParam`).
/// - Grpc allows `AuthorizationHeader`/`Header` (no `Cookie`, no `QueryParam`).
/// - Wasm allows all four sources: a `wasm:` source route carries a full
///   HTTP listener, so its capability set matches Http.
fn credential_source_allowed(transport: TransportId, source: &CredentialSource) -> bool {
    match (transport, source) {
        (TransportId::Http, _) | (TransportId::Wasm, _) => true,
        (TransportId::Ws, CredentialSource::QueryParam { .. })
        | (TransportId::Mcp, CredentialSource::QueryParam { .. }) => false,
        (TransportId::Ws, _) | (TransportId::Mcp, _) => true,
        (
            TransportId::Grpc,
            CredentialSource::AuthorizationHeader | CredentialSource::Header { .. },
        ) => true,
        (TransportId::Grpc, _) => false,
    }
}

/// Resolve the plan's provider: a declared name wins (and must exist);
/// otherwise the sole registered provider is used. Zero providers or
/// multiple unnamed providers fail loudly — never a `Public` downgrade.
fn resolve_plan_provider(
    route_id: &str,
    declared: Option<&str>,
    providers: &ProviderRegistry,
) -> Result<(String, Arc<ProviderEntry>), CamelError> {
    let names = providers.names();
    match declared {
        Some(name) => match providers.resolve(name) {
            Some(entry) => Ok((name.to_string(), entry)),
            None => Err(CamelError::RouteError(format!(
                "route '{route_id}' declares security provider '{name}' but it is not registered (available: [{}])",
                names.join(", ")
            ))),
        },
        None => match names.len() {
            0 => Err(CamelError::RouteError(format!(
                "route '{route_id}' declares security but no authentication provider is registered; \
                 register a provider or declare security_policy.provider"
            ))),
            1 => {
                let name = names.into_iter().next().expect("len checked == 1"); // allow-unwrap
                let entry = providers
                    .resolve(&name)
                    .expect("sole provider must resolve"); // allow-unwrap
                Ok((name, entry))
            }
            _ => Err(CamelError::RouteError(format!(
                "route '{route_id}' declares security but multiple providers are registered \
                 ([{}]); declare security_policy.provider to select one",
                names.join(", ")
            ))),
        },
    }
}

/// Compile the [`RouteSecurityPlan`] for a route definition.
///
/// `Ok(None)` means "not a server consumer" (`timer:`, `direct:`, …): the
/// every-server-route invariant applies only to consumer-backed routes the
/// controller starts, so non-consumer schemes skip plan attachment.
///
/// Classification is fail-closed: a route declaring any security (policy,
/// authenticator, or provider name) never downgrades to `Public` — a missing
/// or ambiguous provider is a [`CamelError::RouteError`] naming the route.
/// A route declaring nothing classifies `Public`.
///
/// Wrapper routes (`master:<lock>:<delegate>`) are classified on the
/// effective delegate URI; the wrapper contributes no transport policy, so a
/// wrapped server route compiles the same plan as its unwrapped delegate (with
/// the delegate transport and credential-source capability). A wrapped
/// non-server route compiles no plan (`Ok(None)`) when it declares no
/// security, and is rejected with a route-naming error
/// ([`WRAPPED_NON_SERVER_SECURITY_REJECTION`]) when it declares any security.
/// Rejected wrapper shapes are never classified as non-server delegates:
/// chains with more than one wrapper layer ([`NESTED_WRAPPER_REJECTION`]),
/// chains still wrapped after [`MAX_WRAPPER_DEPTH`], and malformed `master:`
/// wrappers ([`MALFORMED_WRAPPER_REJECTION`]) are rejected with a route-naming
/// error before the transport lookup.
pub fn compile_route_security_plan(
    definition: &RouteDefinition,
    providers: &ProviderRegistry,
) -> Result<Option<RouteSecurityPlan>, CamelError> {
    let raw_uri = definition.from_uri();
    let effective = effective_consumer_uri(raw_uri);
    let route_id = definition.route_id();

    // A chain still wrapped after the depth bound is an unresolved delegate,
    // not a classified non-server consumer: fail closed naming the route.
    if unwrap_delegate_uri(effective).is_some() {
        return Err(CamelError::RouteError(format!(
            "route '{route_id}': wrapper chain exceeds the maximum wrapper depth"
        )));
    }

    // More than one wrapper layer is an unsupported nested chain (the
    // immediate delegate context cannot resolve an inner wrapper).
    let first_delegate = unwrap_delegate_uri(raw_uri);
    if let Some(first) = first_delegate
        && unwrap_delegate_uri(first).is_some()
    {
        return Err(CamelError::RouteError(format!(
            "route '{route_id}': {NESTED_WRAPPER_REJECTION}"
        )));
    }

    // A `master:` raw URI that does not unwrap is malformed (missing or
    // empty lock/delegate), not a non-wrapper consumer: reject it before the
    // transport lookup so a security declaration cannot be discarded
    // fail-open. An outer wrapper whose delegate is itself a malformed
    // `master:` URI (e.g. `master:outer:master:inner`) is also malformed: it
    // escaped the nested-chain check because the inner layer does not unwrap.
    // The scheme comparison is case-sensitive like `MasterUriConfig::parse`.
    let wrapped = first_delegate.is_some();
    let malformed_inner = first_delegate.is_some_and(|delegate| {
        delegate.split(':').next() == Some("master") && unwrap_delegate_uri(delegate).is_none()
    });
    if (!wrapped && raw_uri.split(':').next() == Some("master")) || malformed_inner {
        return Err(CamelError::RouteError(format!(
            "route '{route_id}': {MALFORMED_WRAPPER_REJECTION}"
        )));
    }
    let policy = definition.security_policy_config();
    let declared_provider = definition.security_provider();
    let authenticator = definition.security_authenticator();
    let declared = policy.is_some() || declared_provider.is_some() || authenticator.is_some();

    let Some(transport) = consumer_transport_from_uri(effective) else {
        // A security declaration cannot be forwarded to or enforced for a
        // non-server delegate: reject it before the non-server no-plan
        // short-circuit so the shape is never classified as non-server.
        if wrapped && declared {
            return Err(CamelError::RouteError(format!(
                "route '{route_id}': {WRAPPED_NON_SERVER_SECURITY_REJECTION}"
            )));
        }
        return Ok(None);
    };

    // No security declaration at all → Public (no provider, no extraction).
    if !declared {
        return Ok(Some(RouteSecurityPlan {
            access_mode: AccessMode::Public,
            provider_ref: None,
            transport,
            credential_sources: Vec::new(),
            audience_binding: None,
        }));
    }

    // Provider resolution is uniform across Access modes: declared name wins,
    // else sole provider; zero or ambiguous → error naming the route.
    let (provider_ref, entry) = resolve_plan_provider(route_id, declared_provider, providers)?;

    // Route-level audiences override the provider's audiences; issuers always
    // come from the provider. Absent override → provider binding verbatim.
    let audience_binding = match definition.security_audiences() {
        Some(audiences) => Some(AudienceBinding {
            issuers: entry
                .audience_binding
                .as_ref()
                .map(|b| b.issuers.clone())
                .unwrap_or_default(),
            audiences: audiences.to_vec(),
        }),
        None => entry.audience_binding.clone(),
    };

    let (access_mode, credential_sources) = match policy {
        Some(sp) => (
            AccessMode::Authorized(Arc::clone(&sp.policy)),
            sp.credential_sources.clone(),
        ),
        // Authenticate-only: principal required, no authorization policy.
        // Fail-closed default extraction source (ADR-0033).
        None => (
            AccessMode::Authenticated,
            vec![CredentialSource::AuthorizationHeader],
        ),
    };

    // Capability check: reject sources the transport cannot carry.
    for source in &credential_sources {
        if !credential_source_allowed(transport, source) {
            return Err(CamelError::RouteError(format!(
                "route '{route_id}': credential source {} is not supported on {} transport", // allow-secret
                source.variant_name(),
                transport_name(transport)
            )));
        }
    }

    Ok(Some(RouteSecurityPlan {
        access_mode,
        provider_ref: Some(provider_ref),
        transport,
        credential_sources,
        audience_binding,
    }))
}

/// Dispatch-time plan gate (bd rc-4y3th): enforces the compiled
/// [`RouteSecurityPlan`] at the outermost dispatch boundary of the embedding
/// compile path. Mirrors `camel_processor::security_policy_layer::SecurityPolicyLayer`'s
/// Layer/Service shape, with one deliberate difference: readiness is isolated.
///
/// `poll_ready` always returns `Ready(Ok(()))` and never forwards downstream
/// readiness. A carrier-less (or cross-provider) exchange must surface the raw
/// `CamelError::Unauthenticated` denial regardless of the inner pipeline's
/// readiness state — forwarding readiness would let a `Pending` inner stall
/// the denial or an unrelated readiness `Err` preempt it.
#[derive(Clone)]
struct DispatchPlanGate {
    plan: RouteSecurityPlan,
}

impl DispatchPlanGate {
    fn new(plan: RouteSecurityPlan) -> Self {
        Self { plan }
    }
}

impl<S> Layer<S> for DispatchPlanGate {
    type Service = DispatchPlanGateService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        DispatchPlanGateService {
            inner,
            plan: self.plan.clone(),
        }
    }
}

struct DispatchPlanGateService<S> {
    inner: S,
    plan: RouteSecurityPlan,
}

impl<S: Clone> Clone for DispatchPlanGateService<S> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            plan: self.plan.clone(),
        }
    }
}

impl<S> Service<Exchange> for DispatchPlanGateService<S>
where
    S: Service<Exchange, Response = Exchange, Error = CamelError> + Clone + Send + 'static,
    S::Future: Send,
{
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        // Isolate downstream readiness: the dispatch check runs in `call`,
        // so a never-ready or readiness-error inner pipeline can never preempt
        // the raw authentication denial (see the gate tests).
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, exchange: Exchange) -> Self::Future {
        if let Err(denial) = camel_auth::enforce_dispatch(&self.plan, &exchange) {
            // Denied: return the raw denial WITHOUT cloning, polling or
            // calling the inner service. Nothing downstream runs.
            return Box::pin(std::future::ready(Err(denial)));
        }

        // Admitted: take ONE owned instance, ready THAT exact instance, then
        // call it. `CircuitBreakerService` claims its half-open probe slot in
        // `poll_ready` and its `call` does not gate
        // (`camel_processor/src/circuit_breaker.rs:263-315,345-350`), so
        // readying clone A and calling clone B would let two concurrent calls
        // bypass the single-probe reservation. A readiness `Err` propagates
        // verbatim and no unreadied instance is ever called.
        let mut svc = self.inner.clone();
        Box::pin(async move {
            tower::ServiceExt::ready(&mut svc).await?;
            svc.call(exchange).await
        })
    }
}

/// Wrap `processor` in the dispatch plan gate for non-Public plans.
///
/// `Public` plans (and `None` plans, handled by the caller) never gain a
/// carrier requirement, so they are returned unwrapped.
pub(crate) fn apply_dispatch_gate(
    processor: BoxProcessor,
    plan: &RouteSecurityPlan,
) -> BoxProcessor {
    if matches!(plan.access_mode, AccessMode::Public) {
        return processor;
    }
    BoxProcessor::new(DispatchPlanGate::new(plan.clone()).layer(processor))
}

/// Task 1.8 — plan compilation tests. The module name IS the test filter:
/// `cargo test -p camel-core compile_route_security`.
#[cfg(test)]
#[path = "route_compiler_ext_tests.rs"]
mod compile_route_security;

/// Dispatch gate tests (bd rc-4y3th): production `DispatchPlanGateService`
/// over toy readiness-probing inners and the real circuit breaker.
#[cfg(test)]
#[path = "route_security_tests.rs"]
mod route_security_tests;

/// Wrapper-unwrapping tests (bd rc-c3vds fix): the effective-consumer
/// unwrapping and its termination guard.
#[cfg(test)]
mod wrapper_consumer_tests {
    use super::*;

    #[test]
    fn wrapper_over_http_is_http() {
        assert!(route_is_http_consumer(
            "master:lock:http://127.0.0.1:8080/x"
        ));
        assert!(route_is_http_consumer(
            "master:lock:https://example.test/x?q=1"
        ));
        // Nested wrappers unwrap recursively.
        assert!(route_is_http_consumer(
            "master:outer:master:inner:http://127.0.0.1:8080/x"
        ));
    }

    #[test]
    fn wrapper_over_non_http_stays_non_http() {
        assert!(!route_is_http_consumer("master:lock:seda:jobs"));
        assert!(!route_is_http_consumer("master:lock:timer:tick"));
        // Direct non-HTTP consumers are unaffected.
        assert!(!route_is_http_consumer("seda:jobs"));
        assert!(!route_is_http_consumer("timer:tick"));
        assert!(route_is_http_consumer("http://127.0.0.1:8080/x"));
    }

    #[test]
    fn malformed_wrapper_does_not_unwrap() {
        assert!(!route_is_http_consumer("master:lock"));
        assert!(!route_is_http_consumer("master::http://127.0.0.1:8080/x"));
        assert!(!route_is_http_consumer("master:lock:"));
        // The master parser is case-sensitive; classification mirrors it.
        assert!(!route_is_http_consumer(
            "Master:lock:http://127.0.0.1:8080/x"
        ));
    }

    #[test]
    fn wrapper_unwrapping_is_cycle_safe() {
        // A pathological nested chain terminates at the depth bound instead of
        // recursing; past the bound the terminal scheme is the wrapper itself
        // → non-HTTP (fail-closed).
        let mut uri = String::from("http://127.0.0.1:8080/x");
        for _ in 0..MAX_WRAPPER_DEPTH + 2 {
            uri = format!("master:lock:{uri}");
        }
        assert!(!route_is_http_consumer(&uri));
        // Exactly at the bound still unwraps to the HTTP terminal.
        let mut uri = String::from("http://127.0.0.1:8080/x");
        for _ in 0..MAX_WRAPPER_DEPTH {
            uri = format!("master:lock:{uri}");
        }
        assert!(route_is_http_consumer(&uri));
        // A self-similar chain (same lock and tail repeated) also terminates.
        assert_eq!(
            effective_consumer_uri("master:a:master:a:master:a:seda:jobs"),
            "seda:jobs"
        );
    }
}
