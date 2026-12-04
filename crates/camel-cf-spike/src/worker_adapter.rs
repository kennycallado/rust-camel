//! The Worker adapter: the only module that touches `worker` types.
//!
//! No project `unsafe`, and no `worker::send` wrapper. The one place a
//! `!Send` JavaScript future exists (`fetch`) runs inside a local task; the
//! `Send` side only awaits a `futures::channel::oneshot` receiver and owns
//! plain data (strings and bytes). Dropping the receiver cancels the local
//! task, which aborts the JavaScript request.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::future::Future;
use std::rc::Rc;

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
use crate::gateway::{Gateway, GatewayConfig, GatewayRequest, GatewayResponse, worker_profile};

const MAX_REQUEST_BYTES: usize = 64 * 1024;

thread_local! {
    // Thread-local state is not `Send`-checked: it never crosses a thread.
    static ENV: RefCell<Option<Env>> = const { RefCell::new(None) };
    static GATEWAY: RefCell<Option<Rc<Gateway>>> = const { RefCell::new(None) };
}

struct WorkerUpstream {
    bindings: BTreeSet<String>,
}

#[async_trait]
impl Upstream for WorkerUpstream {
    fn has_binding(&self, binding: &str) -> bool {
        self.bindings.contains(binding)
            && ENV.with(|e| {
                e.borrow()
                    .as_ref()
                    .is_some_and(|env| env.service(binding).is_ok())
            })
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
    let env = ENV
        .with(|e| e.borrow().clone())
        .ok_or_else(|| transport("environment not initialised"))?;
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
fn caller_gone(request: &Request) -> impl Future<Output = ()> + use<> {
    let signal = request.signal();
    let (tx, rx) = oneshot::channel::<()>();
    let mut tx = Some(tx);
    let keep: Option<Closure<dyn FnMut()>> = if signal.aborted() {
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
    async move {
        let _keep = keep;
        let _ = rx.await;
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
    let bindings = env
        .var("UPSTREAM_BINDINGS")
        .map(|v| v.to_string())
        .unwrap_or_else(|_| "UPSTREAM".into())
        .split(',')
        .map(|s| s.trim().to_string())
        .collect();
    // A deployment may knowingly accept per-instance state (rate limits are
    // then per isolate, not global). Off by default.
    let instance_local = env
        .var("INSTANCE_LOCAL_STATE")
        .is_ok_and(|v| v.to_string() == "accept");
    let (routes_yaml, profile) = match env.var("ROUTES_VARIANT").map(|v| v.to_string()) {
        Ok(v) if v == "throttle" => (
            crate::ROUTES_THROTTLE,
            worker_profile().with(camel_core::route_capability::Capability::SharedState),
        ),
        _ if instance_local => (
            crate::ROUTES,
            worker_profile().with(camel_core::route_capability::Capability::SharedState),
        ),
        _ => (crate::ROUTES, worker_profile()),
    };
    let built = Gateway::build(GatewayConfig {
        routes_yaml,
        profile,
        upstream: std::sync::Arc::new(WorkerUpstream { bindings }),
        credentials: credentials(env),
        max_request_bytes: MAX_REQUEST_BYTES,
    })
    .map_err(|e| e.to_string())?;
    let built = Rc::new(built);
    GATEWAY.with(|g| *g.borrow_mut() = Some(Rc::clone(&built)));
    Ok(built)
}

async fn read_capped(request: &mut Request, cap: usize) -> Result<Vec<u8>, ()> {
    // A request without a body (GET, HEAD) has no stream to read.
    let Ok(mut stream) = request.stream() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| ())?;
        if out.len() + chunk.len() > cap {
            return Err(());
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
    ENV.with(|e| *e.borrow_mut() = Some(env.clone()));
    let gateway = match gateway(&env) {
        Ok(g) => g,
        Err(e) => {
            console_error!("gateway build failed: {e}");
            return Response::error("service misconfigured", 500);
        }
    };
    let url = req.url()?;
    let method = req.method().to_string();
    let headers: Vec<(String, String)> = req.headers().entries().collect();
    let gone = caller_gone(&req);
    let Ok(body) = read_capped(&mut req, MAX_REQUEST_BYTES).await else {
        return Response::error("request body too large", 413);
    };
    let response = gateway
        .handle(
            GatewayRequest {
                method,
                path: url.path().to_string(),
                query: url.query().map(str::to_string),
                headers,
                body,
            },
            gone,
        )
        .await;
    to_response(response)
}
