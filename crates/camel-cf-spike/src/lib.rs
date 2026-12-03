//! SPIKE ONLY — HTTP request -> Exchange -> compiled camel pipeline -> HTTP response.
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use camel_api::{BoxProcessor, CamelError, Exchange, Message, NoopPlatformService};
use camel_core::{DefaultRouteController, Registry};
use tower::ServiceExt;
use worker::{Context, Env, Request, Response, Result, event};

const ROUTES: &str = include_str!("../routes.yaml");

thread_local! {
    static CONTROLLER: RefCell<Option<DefaultRouteController>> = const { RefCell::new(None) };
    static CACHE: RefCell<HashMap<String, BoxProcessor>> = RefCell::new(HashMap::new());
}

fn controller() -> DefaultRouteController {
    let registry = Arc::new(Mutex::new(Registry::new()));
    let languages = camel_core::language_registry::from_config(
        &camel_language_api::LanguagesConfig::default(),
    );
    DefaultRouteController::with_languages(
        registry,
        languages,
        Arc::new(NoopPlatformService::default()),
    )
}

/// Compile the route lazily on first use, per isolate.
fn pipeline(id: &str) -> std::result::Result<Option<BoxProcessor>, CamelError> {
    if let Some(p) = CACHE.with(|c| c.borrow().get(id).cloned()) {
        return Ok(Some(p));
    }
    let defs = camel_dsl::parse_yaml(ROUTES)?;
    let Some(def) = defs.into_iter().find(|d| d.route_id() == id) else {
        return Ok(None);
    };
    let compiled = CONTROLLER.with(|c| {
        let mut slot = c.borrow_mut();
        let ctl = slot.get_or_insert_with(controller);
        ctl.compile_route_definition(def)
    })?;
    CACHE.with(|c| c.borrow_mut().insert(id.to_string(), compiled.clone()));
    Ok(Some(compiled))
}

#[event(fetch)]
async fn fetch(mut req: Request, _env: Env, _ctx: Context) -> Result<Response> {
    console_error_panic_hook::set_once();
    let url = req.url()?;
    let route_id = url.path().trim_start_matches('/').to_string();
    if route_id == "__ping" {
        return Response::ok("pong");
    }
    let body = req.text().await?;
    let mut msg = Message::new(body);
    for (k, v) in req.headers().entries() {
        msg.set_header(k, v);
    }
    let pipe = match pipeline(&route_id) {
        Ok(Some(p)) => p,
        Ok(None) => return Response::error("no such route", 404),
        Err(e) => return Response::error(format!("compile error: {e}"), 500),
    };
    match pipe.oneshot(Exchange::new(msg)).await {
        Ok(ex) => {
            let text = ex.input.body.as_text().unwrap_or("<non-text>").to_string();
            let mut resp = Response::ok(text)?;
            if let Some(v) = ex.input.header("seen-by").and_then(|v| v.as_str()) {
                resp.headers_mut().set("x-seen-by", v)?;
            }
            Ok(resp)
        }
        Err(e) => Response::error(format!("camel error: {e}"), 500),
    }
}
