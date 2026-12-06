//! Client-visible status proof for the XSD failure boundary
//! (validator-error-boundary, task 1.3).
//!
//! A live `HttpConsumer` serves three `stream_cache` XSD routes. The bridge is
//! a recording mock injected through the private `with_xsd_bridge` seam, so the
//! document-rejection and engine-fault arms can be exercised without a real
//! xml-bridge process. `camel_http::pipeline_error_to_reply` is private, so the
//! 500 mapping is proven through the transport: a raw HTTP/1.1 client reads the
//! status the consumer chose.
//!
//! Both fault kinds the bridge conflates today (document rejection under
//! `VALIDATION_FAILED`, engine transport faults) must answer the 5xx class; an
//! accepted document answers 200. The recorded receipts prove the validator
//! actually reached the bridge, so a registration or launch fault cannot
//! satisfy the 500 assertions by accident.

#[cfg(test)]
mod proof {
    use std::io::ErrorKind;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::time::Duration;

    use async_trait::async_trait;
    use camel_component_http::HttpComponent;
    use camel_component_http::ServerRegistry;
    use camel_core::CamelContext;
    use camel_dsl::yaml::parse_yaml;
    use tokio::io::AsyncReadExt;
    use tokio::io::AsyncWriteExt;

    use super::super::ValidatorComponent;
    use crate::error::ValidatorError;
    use crate::schema_set::SchemaSet;
    use crate::xsd_bridge::XsdBridge;

    /// Per-connect deadline: a wedged listener must fail the test, not park it.
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
    /// Whole-response deadline: the read-to-EOF loop runs only inside this bound.
    const RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);

    /// Minimal XSD the mock bridge never interprets; discovery only needs a
    /// readable, parseable schema file, and `.xsd` inference selects `SchemaType::Xml`.
    const XSD_SCHEMA: &[u8] = br#"<?xml version="1.0"?><xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="order" type="xs:string"/></xs:schema>"#;

    /// Status code and body of one raw HTTP reply.
    struct Reply {
        status: u16,
        body: Vec<u8>,
    }

    /// XSD bridge double that records every validated document and selects the
    /// arm by document marker.
    #[derive(Clone, Default)]
    struct RecordingBridge {
        receipts: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    #[async_trait]
    impl XsdBridge for RecordingBridge {
        async fn register(
            &self,
            _schema_id: &str,
            _set: &SchemaSet,
        ) -> Result<String, ValidatorError> {
            Ok("xsd-mock".to_string())
        }

        async fn validate(
            &self,
            _schema_id: &str,
            doc_bytes: Vec<u8>,
        ) -> Result<(), ValidatorError> {
            self.receipts
                .lock()
                .expect("receipts mutex must not be poisoned")
                .push(doc_bytes.clone());

            let doc = String::from_utf8_lossy(&doc_bytes);
            if doc.contains("reject-doc") {
                return Err(ValidatorError::validation(
                    "XSD validation failed:\n1:1 bad",
                ));
            }
            if doc.contains("engine-doc") {
                return Err(ValidatorError::Transport {
                    message: "bridge down".to_string(),
                    source: None,
                });
            }
            Ok(())
        }
    }

    /// Bind an ephemeral loopback port and stage the listener with the HTTP
    /// component's registry, so the consumer serves this exact socket and no
    /// bind-probe/rebind window exists (itest-bound-ports).
    async fn stage_listener() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind validator test listener");
        let port = listener.local_addr().expect("listener local_addr").port();
        ServerRegistry::global()
            .stage_listener(listener)
            .await
            .expect("stage validator test listener");
        port
    }

    /// Write a minimal XSD to a temp file that the caller keeps alive for the test.
    fn write_xsd() -> tempfile::NamedTempFile {
        use std::io::Write;

        let mut file = tempfile::Builder::new()
            .suffix(".xsd")
            .tempfile()
            .expect("create temp XSD");
        file.write_all(XSD_SCHEMA).expect("write temp XSD");
        file
    }

    /// POST `body` as XML to `path` over raw HTTP/1.1 and read the reply to EOF.
    async fn post_xml(port: u16, path: &str, body: &[u8]) -> Reply {
        let mut sock = tokio::time::timeout(
            CONNECT_TIMEOUT,
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await
        .expect("connect to validator test server timed out after 5s")
        .expect("connect to validator test server");

        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        sock.write_all(head.as_bytes())
            .await
            .expect("write request head");
        sock.write_all(body).await.expect("write request body");

        let mut raw = Vec::new();
        tokio::time::timeout(RESPONSE_TIMEOUT, async {
            let mut chunk = [0u8; 4096];
            loop {
                match sock.read(&mut chunk).await {
                    Ok(0) => break,
                    Ok(n) => raw.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == ErrorKind::ConnectionReset => break,
                    Err(e) => panic!("read response: {e}"),
                }
            }
        })
        .await
        .expect("read response timed out after 10s");

        parse_reply(&raw)
    }

    /// Split a raw HTTP/1.1 reply into its status code and body.
    fn parse_reply(raw: &[u8]) -> Reply {
        let header_end = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("reply must carry a header terminator");
        let head = String::from_utf8_lossy(&raw[..header_end]);
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .expect("reply status line must carry a numeric status");
        Reply {
            status,
            body: raw[header_end + 4..].to_vec(),
        }
    }

    /// Pins the conflated-kind split: while the bridge reports document rejection
    /// under the same kind it uses for parser/setup faults, an XSD rejection stays
    /// `ProcessorError` (500) and does not get promoted to 400. An engine transport
    /// fault answers 500 through the same arm, and an accepted document answers 200.
    #[tokio::test(flavor = "multi_thread")]
    async fn xsd_pinned_split_status_proof() {
        let bridge = RecordingBridge::default();
        let receipts = Arc::clone(&bridge.receipts);
        let reject_schema = write_xsd();
        let engine_schema = write_xsd();
        let ok_schema = write_xsd();
        let port = stage_listener().await;

        let yaml = format!(
            r#"
    routes:
      - id: xsd-reject
        from: "http://127.0.0.1:{port}/xsd-reject"
        steps:
          - stream_cache: true
          - to: "validator:{reject}"
      - id: xsd-engine
        from: "http://127.0.0.1:{port}/xsd-engine"
        steps:
          - stream_cache: true
          - to: "validator:{engine}"
      - id: xsd-ok
        from: "http://127.0.0.1:{port}/xsd-ok"
        steps:
          - stream_cache: true
          - to: "validator:{ok}"
    "#,
            reject = reject_schema.path().display(),
            engine = engine_schema.path().display(),
            ok = ok_schema.path().display(),
        );

        let mut ctx = CamelContext::builder()
            .build()
            .await
            .expect("build context");
        ctx.register_component(ValidatorComponent::with_xsd_bridge(Arc::new(bridge)));
        ctx.register_component(HttpComponent::new());
        for def in parse_yaml(&yaml).expect("parse route YAML") {
            ctx.add_route_definition(def).await.expect("add route");
        }
        ctx.start().await.expect("start context");

        let rejected = post_xml(port, "/xsd-reject", b"<reject-doc/>").await;
        assert_eq!(
            rejected.status,
            500,
            "XSD document rejection must stay 5xx while the bridge conflates fault kinds, body: {}",
            String::from_utf8_lossy(&rejected.body)
        );
        assert_eq!(
            String::from_utf8_lossy(&rejected.body),
            "Internal Server Error",
            "the 500 fallback body is plain text, no JSON code"
        );

        let engine = post_xml(port, "/xsd-engine", b"<engine-doc/>").await;
        assert_eq!(
            engine.status,
            500,
            "an XSD engine fault must answer 5xx, body: {}",
            String::from_utf8_lossy(&engine.body)
        );
        assert_eq!(
            String::from_utf8_lossy(&engine.body),
            "Internal Server Error",
            "the 500 fallback body is plain text, no JSON code"
        );

        let ok = post_xml(port, "/xsd-ok", b"<ok-doc/>").await;
        assert_eq!(
            ok.status,
            200,
            "an accepted document must answer 200, body: {}",
            String::from_utf8_lossy(&ok.body)
        );

        let recorded = receipts
            .lock()
            .expect("receipts mutex must not be poisoned")
            .clone();
        for doc in [
            b"<reject-doc/>".as_slice(),
            b"<engine-doc/>".as_slice(),
            b"<ok-doc/>".as_slice(),
        ] {
            assert!(
                recorded.iter().any(|receipt| receipt == doc),
                "the bridge must have received {}, got receipts: {:?}",
                String::from_utf8_lossy(doc),
                recorded
                    .iter()
                    .map(|r| String::from_utf8_lossy(r).into_owned())
                    .collect::<Vec<_>>()
            );
        }

        ctx.stop().await.expect("stop context");
    }
}
