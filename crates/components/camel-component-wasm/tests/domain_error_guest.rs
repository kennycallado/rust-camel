//! End-to-end probe for the `host.domain-error` host function (bd rc-iqtf0).
//!
//! The pre-built guest fixture calls the host import `host.domain-error`,
//! receives the yielded `wasm-error`, and returns it unchanged from
//! `process`. The host must decode that payload into
//! [`CamelError::Business`] and surface it through
//! [`WasmProducer::call`] rather than mapping it to a processor error.
//!
//! Per the ADR-0054 contract this file may contain only `#[ignore]` tests:
//! the fixture `.wasm` artifact is built out of band, so the suite skips by
//! default. The test asserts the artifact exists before anything else, so a
//! missing fixture fails loudly instead of passing silently.
//!
//! Run with:
//! `cargo test -p camel-component-wasm --test domain_error_guest -- --ignored`

use std::path::PathBuf;
use std::sync::Arc;

use camel_api::Body;
use camel_api::CamelError;
use camel_api::Exchange;
use camel_api::Message;
use camel_component_api::NoOpComponentContext;
use camel_component_api::test_support::NoopRuntimeObservability;
use camel_component_wasm::WasmConfig;
use camel_component_wasm::producer::WasmProducer;
use futures::future::poll_fn;
use tower::Service;

/// Path to the pre-built domain-error probe guest.
fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("domain-error-guest.wasm")
}

#[ignore = "requires pre-built guest wasm (see fixtures README)"]
#[tokio::test]
async fn host_domain_error_crosses_guest_boundary() {
    let path = fixture_path();
    assert!(
        path.is_file(),
        "missing guest fixture at {}; build it from inside the standalone guest \
         crate: cd crates/components/camel-component-wasm/tests/fixtures/domain-error-guest \
         && cargo build --release --target wasm32-wasip2, then copy \
         target/wasm32-wasip2/release/domain_error_guest.wasm into tests/fixtures/ \
         (see crates/components/camel-component-wasm/tests/fixtures/README.md)",
        path.display()
    );

    let mut producer = WasmProducer::new(
        path,
        Arc::new(NoOpComponentContext),
        WasmConfig::default(),
        Arc::new(NoopRuntimeObservability),
    );

    // Tower protocol: readiness before the call.
    poll_fn(|cx| producer.poll_ready(cx))
        .await
        .expect("poll_ready should succeed");

    let exchange = Exchange::new(Message::new(Body::Text("probe".into())));
    let result = producer.call(exchange).await;

    // CamelError has no PartialEq, so bind the fields explicitly.
    match result {
        Err(CamelError::Business {
            code,
            kind,
            message,
            data,
        }) => {
            assert_eq!(
                code, "E2E_PROBE_CODE",
                "business code must survive the boundary"
            );
            assert_eq!(
                kind, "e2e-probe-kind",
                "business kind must survive the boundary"
            );
            assert_eq!(
                message, "e2e probe: domain error crossed the boundary",
                "business message must survive the boundary"
            );
            assert!(data.is_none(), "data must stay None, got {data:?}");
        }
        Err(e) => panic!("expected Business with probe fields, got {e:?}"),
        Ok(o) => panic!("expected Business with probe fields, got Ok: {o:?}"),
    }
}
