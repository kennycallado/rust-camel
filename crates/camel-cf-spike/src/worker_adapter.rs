//! The Worker adapter: the only module that touches `worker` types.
//!
//! No project `unsafe`, and no `worker::send` wrapper. The one place a
//! `!Send` JavaScript future exists (`fetch`) runs inside a local task; the
//! `Send` side only awaits a `futures::channel::oneshot` receiver and owns
//! plain data (strings and bytes). Dropping the receiver cancels the local
//! task, which aborts the JavaScript request.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context as TaskContext, Poll};

use async_trait::async_trait;
use camel_api::security_policy::Principal;
use futures::channel::oneshot;
use futures::{FutureExt, StreamExt, pin_mut, select_biased};
use worker::wasm_bindgen::JsCast;
use worker::wasm_bindgen::prelude::Closure;
use worker::{
    Context, Env, Headers, Method, Request, RequestInit, RequestRedirect, Response, console_error,
    event, web_sys,
};

use crate::egress::{Upstream, UpstreamError, UpstreamRequest, UpstreamResponse};
use crate::gateway::{
    Gateway, GatewayConfig, GatewayRequest, GatewayResponse, worker_profile,
    worker_profile_accepting_instance_state,
};

const MAX_REQUEST_BYTES: usize = 64 * 1024;

thread_local! {
    // Thread-local state is not `Send`-checked: it never crosses a thread.
    // Per-request `Env`s, keyed by scope id. Entries live exactly as long as
    // their `RequestScope`.
    static SCOPES: RefCell<HashMap<u64, Env>> = RefCell::new(HashMap::new());
    // The gateway is built once per isolate. It holds no request state.
    static GATEWAY: RefCell<Option<Rc<Gateway>>> = const { RefCell::new(None) };
}

/// One request's `Env`, registered for as long as the request runs. Dropping
/// it (response sent, or the handler future dropped on cancellation) removes
/// the entry, so a late call cannot find it.
struct RequestScope(u64);

impl RequestScope {
    fn enter(env: &Env) -> Self {
        // Unguessable ids: the id travels in an exchange property, so a route
        // author who can write properties still cannot name another live
        // request's scope. The ids come from the platform's cryptographic
        // source (`crypto.getRandomValues`), not `Math.random`, whose state
        // can be recovered from a few outputs. Collisions are re-drawn.
        let id = SCOPES.with(|s| {
            let mut scopes = s.borrow_mut();
            loop {
                let mut bytes = [0u8; 8];
                // `crypto.getRandomValues` always exists in the Workers runtime.
                getrandom::fill(&mut bytes).expect("crypto available"); // allow-unwrap
                let id = u64::from_le_bytes(bytes) & ((1 << 53) - 1);
                if id != 0 && !scopes.contains_key(&id) {
                    scopes.insert(id, env.clone());
                    return id;
                }
            }
        });
        Self(id)
    }

    fn id(&self) -> u64 {
        self.0
    }
}

impl Drop for RequestScope {
    fn drop(&mut self) {
        SCOPES.with(|s| s.borrow_mut().remove(&self.0));
    }
}

fn scoped_env(scope: Option<u64>) -> Option<Env> {
    scope.and_then(|id| SCOPES.with(|s| s.borrow().get(&id).cloned()))
}

/// The bindings that existed in the `Env` the gateway was built from. The
/// check is made once, at build: a typo in a route fails the route at load.
struct WorkerUpstream {
    bindings: BTreeSet<String>,
}

#[async_trait]
impl Upstream for WorkerUpstream {
    fn has_binding(&self, binding: &str) -> bool {
        self.bindings.contains(binding)
    }

    async fn call(&self, request: UpstreamRequest) -> Result<UpstreamResponse, UpstreamError> {
        let (mut tx, rx) = oneshot::channel();
        worker::wasm_bindgen_futures::spawn_local(async move {
            let work = fetch_once(request).fuse();
            let cancelled = tx.cancellation().fuse();
            pin_mut!(work, cancelled);
            let outcome = select_biased! {
                r = work => r,
                _ = cancelled => Err(UpstreamError::Cancelled),
            };
            let _ = tx.send(outcome);
        });
        rx.await.unwrap_or(Err(UpstreamError::Cancelled))
    }
}

async fn fetch_once(req: UpstreamRequest) -> Result<UpstreamResponse, UpstreamError> {
    let transport = |m: &str| UpstreamError::Transport(m.to_string());
    // No scope: the exchange did not come from a gateway request. A scope that
    // is gone: the request ended or was cancelled while this call was queued.
    if req.scope.is_none() {
        return Err(transport("call outside a request scope"));
    }
    let env = scoped_env(req.scope).ok_or(UpstreamError::Cancelled)?;
    let fetcher = env
        .service(&req.binding)
        .map_err(|_| transport("service binding unavailable"))?;

    let controller = web_sys::AbortController::new().map_err(|_| transport("abort controller"))?;
    // Dropping this future (caller gone) must abort the JS request.
    let _guard = AbortOnDrop(controller.clone());

    let mut init = RequestInit::new();
    let headers = Headers::new();
    for (k, v) in &req.headers {
        headers
            .set(k, v)
            .map_err(|_| transport("invalid request header"))?;
    }
    init.with_method(Method::from(req.method.clone()))
        .with_redirect(RequestRedirect::Manual)
        .with_headers(headers);
    if !req.body.is_empty() {
        init.with_body(Some(worker::js_sys::Uint8Array::from(&req.body[..]).into()));
    }
    let sys_init: web_sys::RequestInit = (&init).into();
    sys_init.set_signal(Some(&controller.signal()));
    // The host part is never used: a service binding routes by binding.
    let sys_request = web_sys::Request::new_with_str_and_init(
        &format!("https://binding.invalid{}", req.path_and_query),
        &sys_init,
    )
    .map_err(|_| transport("request construction"))?;

    let work = async {
        let mut response = fetcher
            .fetch_request(Request::from(sys_request))
            .await
            .map_err(|_| transport("fetch failed"))?;
        let status = response.status_code();
        if (300..400).contains(&status) {
            return Err(UpstreamError::RedirectRefused);
        }
        if response
            .headers()
            .get("content-length")
            .ok()
            .flatten()
            .and_then(|v| v.parse::<usize>().ok())
            .is_some_and(|n| n > req.max_response_bytes)
        {
            return Err(UpstreamError::ResponseTooLarge);
        }
        let headers: Vec<(String, String)> = response.headers().entries().collect();
        let mut body = Vec::new();
        let mut stream = response.stream().map_err(|_| transport("response body"))?;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| transport("response body"))?;
            if body.len() + chunk.len() > req.max_response_bytes {
                return Err(UpstreamError::ResponseTooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(UpstreamResponse {
            status,
            headers,
            body,
        })
    }
    .fuse();
    let deadline = camel_api::clock::sleep(req.timeout).fuse();
    pin_mut!(work, deadline);
    let outcome = select_biased! {
        r = work => r,
        () = deadline => Err(UpstreamError::Timeout),
    };
    outcome
}

/// Aborting a request that already finished is a no-op, so the guard can
/// abort unconditionally when the call future ends or is dropped.
struct AbortOnDrop(web_sys::AbortController);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Resolves when the incoming request's `AbortSignal` fires (client gone).
///
/// The listener is removed when this future is dropped, whether the request
/// completed or was cancelled, so no closure outlives its request on a
/// signal that may live on.
struct CallerGone {
    signal: worker::AbortSignal,
    listener: Option<Closure<dyn FnMut()>>,
    rx: oneshot::Receiver<()>,
}

impl CallerGone {
    fn new(request: &Request) -> Self {
        let signal = request.signal();
        let (tx, rx) = oneshot::channel::<()>();
        let mut tx = Some(tx);
        let listener = if signal.aborted() {
            if let Some(tx) = tx.take() {
                let _ = tx.send(());
            }
            None
        } else {
            let cb = Closure::<dyn FnMut()>::new(move || {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(());
                }
            });
            let _ = signal.add_event_listener_with_callback("abort", cb.as_ref().unchecked_ref());
            Some(cb)
        };
        Self {
            signal,
            listener,
            rx,
        }
    }
}

impl Future for CallerGone {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<()> {
        // A dropped sender (never expected) also means the caller is gone.
        Pin::new(&mut self.rx).poll(cx).map(|_| ())
    }
}

impl Drop for CallerGone {
    fn drop(&mut self) {
        if let Some(cb) = &self.listener {
            let _ = self
                .signal
                .remove_event_listener_with_callback("abort", cb.as_ref().unchecked_ref());
        }
    }
}

fn credentials(env: &Env) -> Vec<(String, Principal)> {
    #[derive(serde::Deserialize)]
    struct Entry {
        token: String,
        subject: String,
        roles: Vec<String>,
    }
    let Ok(raw) = env.secret("CREDENTIALS") else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<Entry>>(&raw.to_string())
        .unwrap_or_default()
        .into_iter()
        .map(|e| {
            (
                e.token,
                Principal {
                    subject: e.subject,
                    issuer: "worker-secret".into(),
                    audience: vec![],
                    scopes: vec![],
                    roles: e.roles,
                    claims: serde_json::Value::Null,
                },
            )
        })
        .collect()
}

fn gateway(env: &Env) -> Result<Rc<Gateway>, String> {
    if let Some(g) = GATEWAY.with(|g| g.borrow().clone()) {
        return Ok(g);
    }
    // Only bindings that exist in this deployment's `Env` are usable.
    let bindings = env
        .var("UPSTREAM_BINDINGS")
        .map(|v| v.to_string())
        .unwrap_or_else(|_| "UPSTREAM".into())
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|name| env.service(name).is_ok())
        .collect();
    // A deployment may knowingly accept per-instance state (a rate limit is
    // then per isolate, not global). Off by default, and it never enables
    // shared or durable state.
    let profile = if env
        .var("INSTANCE_LOCAL_STATE")
        .is_ok_and(|v| v.to_string() == "accept")
    {
        worker_profile_accepting_instance_state()
    } else {
        worker_profile()
    };
    let routes_yaml = match env.var("ROUTES_VARIANT").map(|v| v.to_string()) {
        Ok(v) if v == "throttle" => crate::ROUTES_THROTTLE,
        _ => crate::ROUTES,
    };
    let built = Gateway::build(GatewayConfig {
        routes_yaml,
        profile,
        upstream: std::sync::Arc::new(WorkerUpstream { bindings }),
        credentials: credentials(env),
        authenticator: None,
        max_request_bytes: MAX_REQUEST_BYTES,
    })
    .map_err(|e| e.to_string())?;
    let built = Rc::new(built);
    GATEWAY.with(|g| *g.borrow_mut() = Some(Rc::clone(&built)));
    Ok(built)
}

enum BodyError {
    TooLarge,
    Unreadable,
}

async fn read_capped(request: &mut Request, cap: usize) -> Result<Vec<u8>, BodyError> {
    // A request without a body (GET, HEAD) has no stream to read.
    let Ok(mut stream) = request.stream() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| BodyError::Unreadable)?;
        if out.len() + chunk.len() > cap {
            return Err(BodyError::TooLarge);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn to_response(r: GatewayResponse) -> worker::Result<Response> {
    if let Some(diag) = &r.diagnostic {
        console_error!("gateway error {}: {diag}", r.status);
    }
    let mut response = Response::from_bytes(r.body)?.with_status(r.status);
    for (k, v) in &r.headers {
        response.headers_mut().set(k, v)?;
    }
    Ok(response)
}

#[event(fetch)]
async fn fetch(mut req: Request, env: Env, _ctx: Context) -> worker::Result<Response> {
    console_error_panic_hook::set_once();
    let gateway = match gateway(&env) {
        Ok(g) => g,
        Err(e) => {
            console_error!("gateway build failed: {e}");
            return Response::error("service misconfigured", 500);
        }
    };
    // Registered before any await and removed on every exit path, including
    // the handler future being dropped.
    let scope = RequestScope::enter(&env);
    let url = req.url()?;
    let method = req.method().to_string();
    let headers: Vec<(String, String)> = req.headers().entries().collect();
    let mut gone = CallerGone::new(&req);

    // Reading the body is an await like any other: the client leaving while
    // it streams in must stop the work.
    let body = {
        let read = read_capped(&mut req, MAX_REQUEST_BYTES);
        futures::pin_mut!(read);
        match futures::future::select(read, &mut gone).await {
            futures::future::Either::Left((Ok(body), _)) => body,
            futures::future::Either::Left((Err(BodyError::TooLarge), _)) => {
                return to_response(gateway_error(
                    413,
                    "payload_too_large",
                    "request body too large",
                ));
            }
            futures::future::Either::Left((Err(BodyError::Unreadable), _)) => {
                return to_response(gateway_error(
                    400,
                    "bad_request",
                    "request body could not be read",
                ));
            }
            futures::future::Either::Right(((), _read)) => {
                return to_response(client_closed());
            }
        }
    };
    let response = gateway
        .handle(
            GatewayRequest {
                method,
                path: url.path().to_string(),
                query: url.query().map(str::to_string),
                headers,
                body,
                scope: Some(scope.id()),
            },
            gone,
        )
        .await;
    to_response(response)
}

fn gateway_error(status: u16, code: &str, message: &str) -> GatewayResponse {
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

fn client_closed() -> GatewayResponse {
    gateway_error(499, "client_closed_request", "client closed request")
}
