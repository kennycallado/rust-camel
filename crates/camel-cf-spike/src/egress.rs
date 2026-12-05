//! `cfbinding:` — outbound requests to an operator-configured service binding.
//!
//! Contract ("worker-egress-v0", see REPORT-PHASE-2):
//! - the destination is a binding name plus a fixed path, both authored in the
//!   route and validated at load; no exchange header, body or property can
//!   choose another destination (`CamelHttpUri`, `CamelHttpPath` and friends
//!   are ignored);
//! - redirects are not followed (the transport must refuse them);
//! - request and response sizes are capped, the call has a mandatory deadline,
//!   and dropping the call cancels the request in flight;
//! - only a fixed header allowlist is forwarded; credentials are never
//!   forwarded from the exchange.
//!
//! Nothing here depends on the Worker runtime: the transport is the
//! [`Upstream`] trait, so the contract is testable natively and the Worker
//! implements it in one place.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use camel_api::{Body, BoxProcessor, CamelError, Exchange, Value};
use camel_component_api::{
    Component, ComponentContext, Consumer, Endpoint, ProducerContext, RuntimeObservability,
};
use tower::Service;

pub const SCHEME: &str = "cfbinding";

/// Exchange property carrying the id of the request scope the exchange runs
/// in. The gateway sets it; a client cannot (properties are not headers). The
/// transport uses it to find the per-request resources (the Worker `Env`) of
/// the request the call belongs to, so no request-specific state lives in a
/// global.
pub const REQUEST_SCOPE_PROPERTY: &str = "CamelCfRequestScope";

pub const MAX_TIMEOUT_MS: u64 = 30_000;
pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
pub const DEFAULT_MAX_BODY_BYTES: usize = 256 * 1024;

/// Request headers that may cross to the upstream. Everything else is dropped.
const FORWARDED_HEADERS: [&str; 3] = ["content-type", "accept", "accept-language"];

#[derive(Debug, Clone)]
pub struct UpstreamRequest {
    pub binding: String,
    pub method: String,
    pub path_and_query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout: Duration,
    pub max_response_bytes: usize,
    /// The request scope this call belongs to (see [`REQUEST_SCOPE_PROPERTY`]).
    /// `None` when the exchange did not run under a gateway request.
    pub scope: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct UpstreamResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpstreamError {
    Timeout,
    /// The caller went away (the call future was dropped).
    Cancelled,
    ResponseTooLarge,
    /// The upstream answered with a redirect; v0 never follows one.
    RedirectRefused,
    Transport(String),
}

#[async_trait]
pub trait Upstream: Send + Sync {
    /// Whether `binding` exists. Checked at load, so a typo fails the route.
    fn has_binding(&self, binding: &str) -> bool;
    async fn call(&self, request: UpstreamRequest) -> Result<UpstreamResponse, UpstreamError>;
}

/// What the endpoint URI parsed to. Built once at load; the producer only ever
/// sees this value, never a raw string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressTarget {
    pub binding: String,
    pub path: String,
    pub method: String,
    pub timeout: Duration,
    pub max_body_bytes: usize,
    pub throw_on_failure: bool,
}

impl EgressTarget {
    pub fn parse(uri: &str) -> Result<Self, CamelError> {
        let fail = |m: String| CamelError::EndpointCreationFailed(format!("cfbinding: {m}"));
        let rest = uri
            .strip_prefix("cfbinding:")
            .ok_or_else(|| fail("URI must start with 'cfbinding:'".into()))?;
        let (binding, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut chars = binding.chars();
        let valid_binding = chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && binding
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !valid_binding {
            return Err(fail(format!(
                "binding name must match ^[A-Z][A-Z0-9_]*$, got '{binding}'"
            )));
        }

        let mut path = None;
        let mut method = "POST".to_string();
        let mut timeout_ms = DEFAULT_TIMEOUT_MS;
        let mut max_body = DEFAULT_MAX_BODY_BYTES;
        let mut throw_on_failure = true;
        let mut seen = BTreeSet::new();
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair
                .split_once('=')
                .ok_or_else(|| fail(format!("option '{pair}' has no value")))?;
            if !seen.insert(k.to_string()) {
                return Err(fail(format!("option '{k}' given twice")));
            }
            match k {
                "path" => path = Some(validate_path(v).map_err(fail)?),
                "method" => {
                    if !["GET", "POST", "PUT", "DELETE", "PATCH"].contains(&v) {
                        return Err(fail(format!("unsupported method '{v}'")));
                    }
                    method = v.to_string();
                }
                "timeoutMs" => {
                    timeout_ms = v
                        .parse()
                        .ok()
                        .filter(|t| (1..=MAX_TIMEOUT_MS).contains(t))
                        .ok_or_else(|| {
                            fail(format!("timeoutMs must be 1..={MAX_TIMEOUT_MS}, got '{v}'"))
                        })?;
                }
                "maxBodyBytes" => {
                    max_body = v
                        .parse()
                        .ok()
                        .filter(|b| (1..=MAX_BODY_BYTES).contains(b))
                        .ok_or_else(|| {
                            fail(format!(
                                "maxBodyBytes must be 1..={MAX_BODY_BYTES}, got '{v}'"
                            ))
                        })?;
                }
                "throwExceptionOnFailure" => {
                    throw_on_failure = match v {
                        "true" => true,
                        "false" => false,
                        _ => return Err(fail(format!("throwExceptionOnFailure '{v}'"))),
                    };
                }
                // No redirects, proxies, TLS options or credentials exist here.
                other => return Err(fail(format!("unknown option '{other}'"))),
            }
        }
        Ok(Self {
            binding: binding.to_string(),
            path: path.ok_or_else(|| fail("option 'path' is required".into()))?,
            method,
            timeout: Duration::from_millis(timeout_ms),
            max_body_bytes: max_body,
            throw_on_failure,
        })
    }
}

/// Absolute path made of unreserved and sub-delimiter characters only: no
/// query, fragment, backslash, dot segments, empty segments or percent
/// escapes, so the string cannot normalize into another destination.
fn validate_path(p: &str) -> Result<String, String> {
    let ok_char = |c: char| c.is_ascii_alphanumeric() || "-._~/".contains(c);
    if !p.starts_with('/') || p.len() > 256 || !p.chars().all(ok_char) {
        return Err(format!(
            "path '{p}' must be an absolute path of [A-Za-z0-9-._~/]"
        ));
    }
    if p != "/"
        && p.split('/')
            .skip(1)
            .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(format!("path '{p}' has an empty or dot segment"));
    }
    Ok(p.to_string())
}

pub struct CfBindingComponent {
    upstream: Arc<dyn Upstream>,
}

impl CfBindingComponent {
    pub fn new(upstream: Arc<dyn Upstream>) -> Self {
        Self { upstream }
    }
}

#[async_trait]
impl Component for CfBindingComponent {
    fn scheme(&self) -> &str {
        SCHEME
    }

    fn create_endpoint(
        &self,
        uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        let target = EgressTarget::parse(uri)?;
        if !self.upstream.has_binding(&target.binding) {
            return Err(CamelError::EndpointCreationFailed(format!(
                "cfbinding: no service binding named '{}' is configured",
                target.binding
            )));
        }
        Ok(Box::new(CfBindingEndpoint {
            uri: uri.to_string(),
            target: Arc::new(target),
            upstream: Arc::clone(&self.upstream),
        }))
    }
}

struct CfBindingEndpoint {
    uri: String,
    target: Arc<EgressTarget>,
    upstream: Arc<dyn Upstream>,
}

impl Endpoint for CfBindingEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        Err(CamelError::EndpointCreationFailed(
            "cfbinding is producer-only".into(),
        ))
    }

    fn create_producer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        Ok(BoxProcessor::new(CfBindingProducer {
            target: Arc::clone(&self.target),
            upstream: Arc::clone(&self.upstream),
        }))
    }
}

#[derive(Clone)]
struct CfBindingProducer {
    target: Arc<EgressTarget>,
    upstream: Arc<dyn Upstream>,
}

impl Service<Exchange> for CfBindingProducer {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut exchange: Exchange) -> Self::Future {
        let target = Arc::clone(&self.target);
        let upstream = Arc::clone(&self.upstream);
        Box::pin(async move {
            let body = materialize(&exchange.input.body, target.max_body_bytes)?;
            let headers = FORWARDED_HEADERS
                .iter()
                .filter_map(|name| {
                    exchange
                        .input
                        .header_ic(name)
                        .and_then(Value::as_str)
                        .map(|v| (name.to_string(), v.to_string()))
                })
                .collect();
            let request = UpstreamRequest {
                binding: target.binding.clone(),
                method: target.method.clone(),
                path_and_query: target.path.clone(),
                headers,
                body,
                timeout: target.timeout,
                max_response_bytes: target.max_body_bytes,
                scope: exchange
                    .property(REQUEST_SCOPE_PROPERTY)
                    .and_then(Value::as_u64),
            };
            let response = upstream
                .call(request)
                .await
                .map_err(|e| failure(&target, e))?;
            if !(200..300).contains(&response.status) && target.throw_on_failure {
                return Err(CamelError::HttpOperationFailed {
                    method: target.method.clone(),
                    url: label(&target),
                    status_code: response.status,
                    status_text: status_text(response.status).to_string(),
                    response_body: Some(truncate(&response.body, 2048)),
                });
            }
            exchange
                .input
                .set_header("CamelHttpResponseCode", Value::from(response.status));
            for (k, v) in &response.headers {
                if k.eq_ignore_ascii_case("content-type") {
                    exchange.input.set_header("Content-Type", v.clone());
                }
            }
            exchange.input.body = match String::from_utf8(response.body) {
                Ok(text) => Body::Text(text),
                Err(e) => Body::Bytes(e.into_bytes().into()),
            };
            Ok(exchange)
        })
    }
}

fn materialize(body: &Body, cap: usize) -> Result<Vec<u8>, CamelError> {
    let bytes = match body {
        Body::Empty => Vec::new(),
        Body::Text(s) | Body::Xml(s) => s.clone().into_bytes(),
        Body::Json(v) => serde_json::to_vec(v)
            .map_err(|e| CamelError::TypeConversionFailed(format!("json body: {e}")))?,
        Body::Bytes(b) => b.to_vec(),
        _ => {
            return Err(CamelError::TypeConversionFailed(
                "cfbinding accepts materialized bodies only (no streams)".into(),
            ));
        }
    };
    if bytes.len() > cap {
        return Err(CamelError::ProcessorError(format!(
            "cfbinding request body of {} bytes exceeds maxBodyBytes {cap}",
            bytes.len()
        )));
    }
    Ok(bytes)
}

/// Destination label for diagnostics: binding and path only.
fn label(t: &EgressTarget) -> String {
    format!("cfbinding:{}{}", t.binding, t.path)
}

fn failure(t: &EgressTarget, e: UpstreamError) -> CamelError {
    let (status_code, status_text, detail) = match e {
        UpstreamError::Timeout => (504, "Upstream Timeout", None),
        UpstreamError::ResponseTooLarge => (502, "Upstream Response Too Large", None),
        UpstreamError::RedirectRefused => (502, "Upstream Redirect Refused", None),
        UpstreamError::Cancelled => return CamelError::ConsumerStopping,
        UpstreamError::Transport(m) => (502, "Bad Gateway", Some(m)),
    };
    CamelError::HttpOperationFailed {
        method: t.method.clone(),
        url: label(t),
        status_code,
        status_text: status_text.to_string(),
        response_body: detail,
    }
}

fn truncate(bytes: &[u8], max: usize) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(max)]).into_owned()
}

fn status_text(status: u16) -> &'static str {
    match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_valid_target() {
        let t = EgressTarget::parse("cfbinding:UPSTREAM?path=/orders/v1&timeoutMs=1500&method=PUT")
            .unwrap();
        assert_eq!(t.binding, "UPSTREAM");
        assert_eq!(t.path, "/orders/v1");
        assert_eq!(t.method, "PUT");
        assert_eq!(t.timeout, Duration::from_millis(1500));
        assert!(t.throw_on_failure);
    }

    #[test]
    fn rejects_destination_tricks_at_load() {
        for bad in [
            "cfbinding:upstream?path=/x",
            "cfbinding:UP-STREAM?path=/x",
            "cfbinding:UPSTREAM",
            "cfbinding:UPSTREAM?path=x",
            "cfbinding:UPSTREAM?path=/a/../b",
            "cfbinding:UPSTREAM?path=//evil",
            "cfbinding:UPSTREAM?path=/a%2Fb",
            "cfbinding:UPSTREAM?path=/a?b",
            "cfbinding:UPSTREAM?path=/a%5Cb",
            "cfbinding:UPSTREAM?path=/x&path=/y",
            "cfbinding:UPSTREAM?path=/x&followRedirects=true",
            "cfbinding:UPSTREAM?path=/x&timeoutMs=0",
            "cfbinding:UPSTREAM?path=/x&timeoutMs=99999999",
            "cfbinding:UPSTREAM?path=/x&method=CONNECT",
            "cfbinding:UPSTREAM?path=/x&maxBodyBytes=99999999",
        ] {
            assert!(EgressTarget::parse(bad).is_err(), "{bad} must be rejected");
        }
    }

    #[test]
    fn a_missing_binding_fails_endpoint_creation() {
        struct None_;
        #[async_trait]
        impl Upstream for None_ {
            fn has_binding(&self, _: &str) -> bool {
                false
            }
            async fn call(&self, _: UpstreamRequest) -> Result<UpstreamResponse, UpstreamError> {
                unreachable!()
            }
        }
        let c = CfBindingComponent::new(Arc::new(None_));
        let err = c
            .create_endpoint(
                "cfbinding:UPSTREAM?path=/x",
                &camel_component_api::NoOpComponentContext,
            )
            .err()
            .expect("must fail");
        assert!(err.to_string().contains("no service binding"), "{err}");
    }
}
