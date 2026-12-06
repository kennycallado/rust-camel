//! Guest probe that crosses the `host.domain-error` boundary (bd rc-iqtf0).
//!
//! Before this fixture no guest in the tree exercised the additive
//! `camel:plugin/host.domain-error` import, so the host's domain-error
//! mapping boundary had no end-to-end witness. This guest calls the import
//! and returns the yielded `wasm-error` unchanged from `process`; the host is
//! expected to decode the probe's `code`, `kind` and `message` into a
//! business error instead of a trap.
//!
//! The exchange argument is ignored: the probe exists only to prove error
//! mapping across the WASM boundary, not payload handling.

use bindings::camel::plugin::types::WasmError;
use bindings::camel::plugin::types::WasmExchange;

mod bindings {
    wit_bindgen::generate!({
        world: "plugin",
        // The host crate's drift-checked WIT copy: this fixture lives at
        // tests/fixtures/domain-error-guest, so three levels up is
        // camel-component-wasm/ and its wit/ directory.
        path: "../../../wit",
    });
}

struct DomainErrorProbe;

impl bindings::Guest for DomainErrorProbe {
    fn init() -> Result<(), String> {
        Ok(())
    }

    async fn process(_exchange: WasmExchange) -> Result<WasmExchange, WasmError> {
        let yielded = bindings::camel::plugin::host::domain_error(
            "E2E_PROBE_CODE",
            "e2e-probe-kind",
            "e2e probe: domain error crossed the boundary",
        );
        // Return the yielded error unchanged: the host owns the decode.
        Err(yielded)
    }
}

bindings::export!(DomainErrorProbe with_types_in bindings);
