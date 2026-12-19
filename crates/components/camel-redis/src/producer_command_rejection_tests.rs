//! Pins the runtime raise path behind the matchable `InvalidUri` on_exceptions
//! kind (bd rc-j73x9, blessed delta specs/dsl/spec.md): a producer-side
//! `command=XREADGROUP` endpoint parses and creates its producer at startup,
//! and the rejection ('XREADGROUP is a consumer-only command') fires per
//! exchange, after connection checkout, propagating unchanged to the route
//! error handler.

use camel_component_api::CamelError;
use camel_component_api::Exchange;
use camel_component_api::Message;

use crate::stream_fake_tests::StreamFakeServer;
use crate::stream_fake_tests::call_producer;

#[tokio::test]
async fn producer_xreadgroup_rejection_raises_invalid_uri_at_runtime() {
    let server = StreamFakeServer::start(Vec::new())
        .await
        .expect("fake server must bind");

    let outcome = call_producer(
        &server,
        "XREADGROUP",
        "&key=s1&group=g&consumer=c&count=10&block=100",
        Exchange::new(Message::default()),
    )
    .await;

    match outcome {
        Err(CamelError::InvalidUri(msg)) => {
            assert!(
                msg.contains("XREADGROUP"),
                "InvalidUri message must name XREADGROUP, got: {msg}"
            );
        }
        other => panic!("expected Err(CamelError::InvalidUri(..)), got: {:?}", other),
    }
}
