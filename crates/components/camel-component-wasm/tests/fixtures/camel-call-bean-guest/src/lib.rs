//! Bean-world guest probe that calls `host.camel-call` (bd rc-igvrl).
//!
//! Proves the bean-path observability handle end to end: on `init` with an
//! `"init-uri"` config pair it calls `camel-call` synchronously, and on
//! `invoke("call", ..)` it treats the input text body as the target URI and
//! calls `camel-call` with a fixed payload. Bean convention transforms
//! `input.body` in place.

use bindings::camel::plugin::types::WasmBody;
use bindings::camel::plugin::types::WasmError;
use bindings::camel::plugin::types::WasmExchange;

mod bindings {
    wit_bindgen::generate!({
        world: "bean",
        // The host crate's drift-checked WIT copy: this fixture lives at
        // tests/fixtures/camel-call-bean-guest, so three levels up is
        // camel-component-wasm/ and its wit/ directory.
        path: "../../../wit",
    });
}

struct CamelCallProbe;

impl bindings::Guest for CamelCallProbe {
    fn init(config: Vec<(String, String)>) -> Result<(), String> {
        let Some((_, uri)) = config.into_iter().find(|(k, _)| k == "init-uri") else {
            return Ok(());
        };
        let call_uri = uri.clone();
        match wit_bindgen::rt::async_support::block_on(
            bindings::camel::plugin::host::camel_call(call_uri, "init-probe".to_string()),
        ) {
            Ok(_) => Ok(()),
            Err(e) => Err(format!("init camel_call to {uri} failed: {e:?}")),
        }
    }

    fn methods() -> Vec<String> {
        vec!["call".to_string()]
    }

    async fn invoke(method: String, mut exchange: WasmExchange) -> Result<WasmExchange, WasmError> {
        if method != "call" {
            return Err(WasmError::ProcessorError(format!(
                "unknown method: {method}"
            )));
        }
        let uri = match &exchange.input.body {
            WasmBody::Text(s) => s.clone(),
            _ => {
                return Err(WasmError::ProcessorError(
                    "camel-call probe requires a text body carrying the target URI".into(),
                ));
            }
        };
        let reply = bindings::camel::plugin::host::camel_call(uri, "probe-payload".to_string()).await?;
        exchange.input.body = WasmBody::Text(reply);
        Ok(exchange)
    }
}

bindings::export!(CamelCallProbe with_types_in bindings);
