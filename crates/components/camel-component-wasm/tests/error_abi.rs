//! Error-ABI integration tests for the `host.domain-error` mapping.
//!
//! Covers the contract that a guest-authored domain payload crosses the
//! boundary as [`CamelError::Business`] while traps, timeouts and malformed
//! payloads keep their historical processor-error mapping.

use camel_api::CamelError;
use camel_api::business_status;
use camel_api::is_mapped_status;

use camel_component_wasm::WasmError;
use camel_component_wasm::bean_bindings::camel::plugin::types::WasmError as BeanWitWasmError;
use camel_component_wasm::bindings::camel::plugin::types::WasmError as PluginWitWasmError;
use camel_component_wasm::error::TrapReason;
use camel_component_wasm::error::encode_domain_error;
use camel_component_wasm::error::map_bean_error;
use camel_component_wasm::error::map_bean_guest_error;
use camel_component_wasm::error::map_plugin_error;
use camel_component_wasm::error::map_plugin_guest_error;
use camel_component_wasm::error::map_source_error;
use camel_component_wasm::source_bindings::camel::plugin::types::WasmError as SourceWitWasmError;

/// Render the crate-level error so a failed assertion names the actual value.
fn describe(err: &WasmError) -> String {
    format!("{err:?}")
}

/// Every mapping path that can carry a guest-authored domain payload.
fn mapped_paths(code: &str, kind: &str, message: &str) -> Vec<WasmError> {
    let payload = encode_domain_error(code, kind, message);
    vec![
        map_plugin_error(PluginWitWasmError::ProcessorError(payload.clone())),
        map_bean_error(BeanWitWasmError::ProcessorError(payload.clone())),
        map_source_error(SourceWitWasmError::ProcessorError(payload.clone())),
        map_plugin_guest_error(PluginWitWasmError::ProcessorError(payload.clone())),
        map_bean_guest_error(BeanWitWasmError::ProcessorError(payload), "m"),
    ]
}

#[test]
fn guest_domain_error_becomes_the_business_variant() {
    let mapped = mapped_paths("ORDER_NOT_FOUND", "not-found", "lookup failed");

    assert_eq!(mapped.len(), 5, "all five mapping paths are covered");

    for err in mapped {
        assert!(
            matches!(&err, WasmError::Domain { .. }),
            "the domain payload must decode on every path, got {}",
            describe(&err)
        );

        let camel: CamelError = err.into();
        assert!(
            matches!(&camel, CamelError::Business { data: None, .. }),
            "expected Business with data: None, got {camel:?}"
        );
        assert!(
            !matches!(&camel, CamelError::ProcessorError(_)),
            "a domain error must never be a ProcessorError, got {camel:?}"
        );
    }
}

#[test]
fn guest_domain_error_code_and_kind_survive_the_boundary() {
    let mapped = mapped_paths("ORDER_NOT_FOUND", "not-found", "lookup failed");

    for err in mapped {
        let camel: CamelError = err.into();
        match &camel {
            CamelError::Business {
                code,
                kind,
                message,
                data,
            } => {
                assert_eq!(code, "ORDER_NOT_FOUND");
                assert_eq!(kind, "not-found");
                assert_eq!(message, "lookup failed");
                assert!(data.is_none(), "data must stay None for this path");
            }
            other => panic!("expected CamelError::Business, got {other:?}"),
        }
        let debug = format!("{camel:?}");
        assert!(
            debug.contains("data: None"),
            "Debug must render data: None, got {debug}"
        );
        assert!(
            !debug.contains("Some("),
            "Debug must not disclose a data payload, got {debug}"
        );
    }
}

#[test]
fn guest_trap_still_becomes_a_processor_error() {
    let engine = wasmtime::Engine::new(&wasmtime::Config::new()).expect("engine");
    let wasm =
        wat::parse_str(r#"(module (func (export "run") (unreachable)))"#).expect("parse WAT");
    let module = wasmtime::Module::new(&engine, wasm).expect("compile");
    let mut store: wasmtime::Store<()> = wasmtime::Store::new(&engine, ());
    let instance = wasmtime::Instance::new(&mut store, &module, &[]).expect("instantiate");
    let func = instance.get_func(&mut store, "run").expect("func 'run'");

    let call = func.call(&mut store, &[], &mut []);
    let trap_error = call.expect_err("unreachable must trap");
    let trap = trap_error
        .downcast_ref::<wasmtime::Trap>()
        .unwrap_or_else(|| panic!("expected a wasmtime::Trap, got: {trap_error}"));

    let reason = WasmError::classify_trap(trap);
    assert_eq!(reason, TrapReason::Unreachable);

    let camel: CamelError = WasmError::Trap {
        plugin: "p".to_string(),
        reason,
    }
    .into();
    assert!(
        matches!(&camel, CamelError::ProcessorError(_)),
        "a trap must stay a ProcessorError, got {camel:?}"
    );
    assert!(
        !matches!(&camel, CamelError::Business { .. }),
        "a trap must never become Business, got {camel:?}"
    );
}

#[test]
fn guest_timeout_keeps_its_current_mapping() {
    let mapped = map_plugin_error(PluginWitWasmError::Timeout);
    assert!(
        matches!(&mapped, WasmError::GuestPanic(msg) if msg == "guest timeout"),
        "the WIT timeout case must keep GuestPanic(\"guest timeout\"), got {}",
        describe(&mapped)
    );

    let camel: CamelError = mapped.into();
    assert!(
        matches!(&camel, CamelError::ProcessorError(_)),
        "a guest timeout must stay a ProcessorError, got {camel:?}"
    );
    assert!(
        !matches!(&camel, CamelError::Business { .. }),
        "a guest timeout must never become Business, got {camel:?}"
    );
}

#[test]
fn domain_error_never_answers_2xx() {
    let decoded = map_plugin_error(PluginWitWasmError::ProcessorError(encode_domain_error(
        "ORDER_NOT_FOUND",
        "not-found",
        "lookup failed",
    )));
    let (decoded_code, decoded_kind) = match &decoded {
        WasmError::Domain { code, kind, .. } => (code.clone(), kind.clone()),
        other => panic!("expected WasmError::Domain, got {other:?}"),
    };

    let cases = [
        (decoded_code.as_str(), decoded_kind.as_str()),
        ("X", "invalid-argument"),
        ("X", "forbidden"),
        ("X", "not-found"),
        ("X", "conflict"),
        ("X", "failed"),
        ("X", "unknown-kind"),
    ];

    for (code, kind) in cases {
        let status = business_status(None, code, kind);
        assert!(
            is_mapped_status(status),
            "status {status} for ({code}, {kind}) must stay in the error domain"
        );
        assert!(
            status >= 400,
            "status {status} for ({code}, {kind}) must be >= 400"
        );
        assert!(
            !(200..300).contains(&status),
            "status {status} for ({code}, {kind}) must never be 2xx"
        );
    }
}

#[test]
fn guest_domain_error_malformed_payload_keeps_path_mapping() {
    let payloads = [
        // (a) bad JSON after the reserved prefix
        "camel.domain-error/v1:not-json".to_string(),
        // (b) missing `message`
        r#"camel.domain-error/v1:{"code":"X","kind":"k"}"#.to_string(),
        // (c) blank code
        encode_domain_error("  ", "k", "m"),
        // (d) blank kind
        encode_domain_error("X", "", "m"),
    ];

    for payload in payloads {
        let plugin_mapped = map_plugin_error(PluginWitWasmError::ProcessorError(payload.clone()));
        assert!(
            matches!(&plugin_mapped, WasmError::GuestPanic(_)),
            "payload {payload:?} must fall back to GuestPanic, got {}",
            describe(&plugin_mapped)
        );

        let plugin_path_mapped =
            map_plugin_guest_error(PluginWitWasmError::ProcessorError(payload.clone()));
        assert!(
            matches!(&plugin_path_mapped, WasmError::GuestPanic(msg) if msg.starts_with("plugin process trapped: ")),
            "payload {payload:?} must keep the streaming path rendering, got {}",
            describe(&plugin_path_mapped)
        );

        let bean_path_mapped =
            map_bean_guest_error(BeanWitWasmError::ProcessorError(payload.clone()), "m");
        assert!(
            matches!(&bean_path_mapped, WasmError::GuestPanic(msg) if msg.starts_with("bean method 'm' trapped: ")),
            "payload {payload:?} must keep the bean path rendering, got {}",
            describe(&bean_path_mapped)
        );

        for mapped in [plugin_mapped, plugin_path_mapped, bean_path_mapped] {
            assert!(
                !matches!(&mapped, WasmError::Domain { .. }),
                "payload {payload:?} must never decode into Domain"
            );
            let camel: CamelError = mapped.into();
            assert!(
                !matches!(&camel, CamelError::Business { .. }),
                "payload {payload:?} must never become Business, got {camel:?}"
            );
        }
    }
}
