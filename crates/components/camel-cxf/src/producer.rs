use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
#[cfg(any(test, feature = "test-util"))]
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};

use camel_api::PROPERTY_HTTP_CONTENT_TYPE_INHERITED;
use camel_component_api::{Body, CamelError, Exchange, Value};
use tokio::sync::Semaphore;
use tower::Service;
use tracing::debug;

use crate::error::CxfError;
use crate::error::is_transport_status;
use crate::pool::{BridgeState, CxfBridgePool, cxf_bridge_client};
use crate::proto::SoapRequest;

/// Map upstream response headers onto the exchange input message.
///
/// Header keys are matched case-insensitively: a mapped `Content-Type` is a
/// route-path write, so the inherited-content-type marker must be cleared.
fn apply_response_header_mapping(
    exchange: &mut Exchange,
    headers: impl IntoIterator<Item = (String, String)>,
) {
    for (k, v) in headers {
        exchange.input.set_header(&k, Value::String(v));
        if k.eq_ignore_ascii_case("content-type") {
            exchange.remove_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED);
        }
    }
}

/// Redacted SOAP service address for logging (bd rc-emsvi): the address is
/// URL-shaped, so it must go through the canonical
/// [`camel_api::redact::redact_url`] — userinfo in every authority window
/// masked, query/fragment replaced by `?[redacted]`/`#[redacted]` sentinels
/// in first-occurrence order, output capped at 256 bytes. Local delegating
/// wrapper mirrors camel-jms (bd rc-eh49) for a unit-testable call site.
fn redact_url(url: &str) -> String {
    camel_api::redact::redact_url(url)
}

/// Slot-recovery request computed from typed evidence. Recovery is
/// bookkeeping for FUTURE explicit sends only; it is never replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecoveryRequest {
    None,
    RefreshSlot,
    RestartSlot,
}

/// Pure decision: non-qualifying failure → no request; qualifying
/// failure with no prior outcome → exactly one refresh; restart only
/// when that refresh fails.
fn recovery_request(
    is_recovery_evidence: bool,
    refresh_outcome: Option<&Result<(), CxfError>>,
) -> RecoveryRequest {
    match (is_recovery_evidence, refresh_outcome) {
        (false, _) => RecoveryRequest::None,
        (true, None) => RecoveryRequest::RefreshSlot,
        (true, Some(Ok(()))) => RecoveryRequest::None,
        (true, Some(Err(_))) => RecoveryRequest::RestartSlot,
    }
}

/// Execute a recovery request against the pool. RefreshSlot →
/// `refresh_slot_channel`; RestartSlot → `restart_slot` (escalation).
async fn apply_recovery(
    pool: &CxfBridgePool,
    key: &str,
    request: RecoveryRequest,
) -> Result<(), CxfError> {
    match request {
        RecoveryRequest::None => Ok(()),
        RecoveryRequest::RefreshSlot => pool.refresh_slot_channel(key).await,
        RecoveryRequest::RestartSlot => {
            pool.restart_slot(key);
            Ok(())
        }
    }
}

fn transport_failure_error(
    status: tonic::Status,
    endpoint: &str,
    refresh_failure: Option<&CxfError>,
) -> CamelError {
    let mut message = format!("CXF gRPC invoke transport error: {status}");
    if let Some(e) = refresh_failure {
        message.push_str(&format!("; refresh failed: {e}"));
    }
    CamelError::ProcessorErrorWithSource(
        message,
        Arc::new(camel_api::OpaqueErrorSource::new(Arc::new(
            CxfError::Transport {
                message: "CXF gRPC invoke transport error".to_string(),
                endpoint: redact_url(endpoint),
                source: Some(status),
            },
        ))),
    )
}

pub struct CxfProducer {
    pool: Arc<CxfBridgePool>,
    profile_name: String,
    wsdl_path: String,
    service_name: String,
    port_name: String,
    address: Option<String>,
    operation: String,
    default_timeout_ms: Option<u64>,
    mtom_enabled: bool,
    attachment_content_type: Option<String>,
    semaphore: Arc<Semaphore>,
    recovery_recorder: Option<Arc<tokio::sync::Mutex<Vec<RecoveryRequest>>>>,
}

impl Clone for CxfProducer {
    fn clone(&self) -> Self {
        Self {
            pool: Arc::clone(&self.pool),
            profile_name: self.profile_name.clone(),
            wsdl_path: self.wsdl_path.clone(),
            service_name: self.service_name.clone(),
            port_name: self.port_name.clone(),
            address: self.address.clone(),
            operation: self.operation.clone(),
            default_timeout_ms: self.default_timeout_ms,
            mtom_enabled: self.mtom_enabled,
            attachment_content_type: self.attachment_content_type.clone(),
            semaphore: Arc::clone(&self.semaphore),
            recovery_recorder: self.recovery_recorder.as_ref().map(Arc::clone),
        }
    }
}

impl CxfProducer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pool: Arc<CxfBridgePool>,
        profile_name: String,
        wsdl_path: String,
        service_name: String,
        port_name: String,
        address: Option<String>,
        operation: String,
        default_timeout_ms: Option<u64>,
        mtom_enabled: bool,
        attachment_content_type: Option<String>,
        _runtime: Arc<dyn camel_component_api::RuntimeObservability>,
    ) -> Self {
        Self {
            pool,
            profile_name,
            wsdl_path,
            service_name,
            port_name,
            address,
            operation,
            default_timeout_ms,
            mtom_enabled,
            attachment_content_type,
            semaphore: Arc::new(Semaphore::new(1)),
            recovery_recorder: None,
        }
    }

    fn body_to_bytes(body: &Body) -> Result<Vec<u8>, CamelError> {
        match body {
            Body::Text(s) => Ok(s.as_bytes().to_vec()),
            Body::Xml(s) => Ok(s.as_bytes().to_vec()),
            Body::Bytes(b) => Ok(b.to_vec()),
            Body::Json(v) => serde_json::to_vec(v)
                .map_err(|e| CamelError::ProcessorError(format!("JSON error: {e}"))),
            Body::Empty => Ok(vec![]),
            Body::Stream(_) => Err(CamelError::ProcessorError(
                "Body::Stream must be materialized before sending to CXF".to_string(),
            )),
            _ => Err(CamelError::ProcessorError(
                "unsupported body type for CXF producer".to_string(),
            )),
        }
    }
}

#[cfg(any(test, feature = "test-util"))]
impl CxfProducer {
    #[allow(clippy::too_many_arguments)]
    pub fn from_channel(
        channel: tonic::transport::Channel,
        profile_name: String,
        wsdl_path: String,
        service_name: String,
        port_name: String,
        address: Option<String>,
        operation: String,
        default_timeout_ms: Option<u64>,
        _runtime: Arc<dyn camel_component_api::RuntimeObservability>,
    ) -> Self {
        use crate::config::CxfPoolConfig;
        use crate::pool::{BridgeSlot, BridgeState};
        use camel_component_api::NetworkRetryPolicy;
        use tokio::sync::watch;

        let pool = Arc::new(
            CxfBridgePool::from_config(CxfPoolConfig {
                profiles: vec![],
                max_bridges: 1,
                bridge_start_timeout_ms: 30_000,
                health_check_interval_ms: 5_000,
                bridge_cache_dir: None,
                version: crate::BRIDGE_VERSION.to_string(),
                bind_address: None,
                listener_tls: None,
                reconnect: NetworkRetryPolicy::default(),
            })
            .expect("valid test pool config"), // allow-unwrap
        );

        let key = CxfBridgePool::slot_key();
        let (state_tx, state_rx) = watch::channel(BridgeState::Ready { channel });
        let slot = Arc::new(BridgeSlot {
            key: key.clone(),
            configured_profiles: vec![],
            bind_address: None,
            listener_tls: None,
            state_rx,
            state_tx,
            process: Arc::new(tokio::sync::Mutex::new(None)),
            health_monitor_handle: Arc::new(tokio::sync::Mutex::new(None)),
        });
        pool.slots.insert(key, slot);
        pool.slot_count.fetch_add(1, Ordering::Relaxed);

        Self {
            pool,
            profile_name,
            wsdl_path,
            service_name,
            port_name,
            address,
            operation,
            default_timeout_ms,
            mtom_enabled: false,
            attachment_content_type: None,
            semaphore: Arc::new(Semaphore::new(1)),
            recovery_recorder: Some(Arc::new(tokio::sync::Mutex::new(Vec::new()))),
        }
    }

    #[cfg(any(test, feature = "test-util"))]
    /// Type-erased view of the recovery request log for tests.
    /// Deterministic because tests read it only after the call future
    /// completed, when the mutex is free.
    pub fn recovery_request_log(&self) -> Vec<&'static str> {
        match &self.recovery_recorder {
            None => Vec::new(),
            Some(rec) => match rec.try_lock() {
                Ok(guard) => guard
                    .iter()
                    .map(|r| match r {
                        RecoveryRequest::None => "none",
                        RecoveryRequest::RefreshSlot => "refresh_slot",
                        RecoveryRequest::RestartSlot => "restart_slot",
                    })
                    .collect(),
                Err(_) => Vec::new(),
            },
        }
    }
}

impl Service<Exchange> for CxfProducer {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn std::future::Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        // Permits are NOT acquired here: a permit reserved in poll_ready is
        // held across the poll_ready/call boundary, wedging the semaphore
        // when a wrapping Service re-readies a clone (tower contract:
        // call() may only reserve resources for its own future).
        // Bridge state check.
        if let Some(slot) = self.pool.slots.get(&CxfBridgePool::slot_key()) {
            match &*slot.state_rx.borrow() {
                BridgeState::Ready { .. } => return Poll::Ready(Ok(())),
                BridgeState::Starting | BridgeState::Restarting { .. } => {
                    // Spawn a task that waits for the next state change and then
                    // wakes this future. Avoids busy-poll while honouring Tower contract.
                    // Guard with try_current: in contexts without a Tokio runtime (e.g.
                    // unit tests) fall back to an immediate wake so the caller can retry.
                    let waker = cx.waker().clone();
                    let mut rx = slot.state_rx.clone();
                    if let Ok(handle) = tokio::runtime::Handle::try_current() {
                        handle.spawn(async move {
                            let _ = rx.changed().await;
                            waker.wake();
                        });
                    } else {
                        waker.wake_by_ref();
                    }
                    return Poll::Pending;
                }
                BridgeState::Degraded(reason) => {
                    return Poll::Ready(Err(CamelError::ProcessorError(format!(
                        "cxf bridge degraded: {reason}"
                    ))));
                }
                BridgeState::Stopped => {
                    return Poll::Ready(Err(CamelError::ProcessorError(
                        "cxf bridge stopped".to_string(),
                    )));
                }
            }
        }
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut exchange: Exchange) -> Self::Future {
        let semaphore = Arc::clone(&self.semaphore);
        let pool = Arc::clone(&self.pool);
        let profile_name = self.profile_name.clone();
        let wsdl_path = self.wsdl_path.clone();
        let service_name = self.service_name.clone();
        let port_name = self.port_name.clone();
        let address = self.address.clone();
        let configured_operation = self.operation.clone();
        let configured_timeout_ms = self.default_timeout_ms;
        let mtom_enabled = self.mtom_enabled;
        let attachment_content_type = self.attachment_content_type.clone();
        let recorder = self.recovery_recorder.clone();

        let correlation_id = exchange.correlation_id().to_string();

        Box::pin(async move {
            // Acquire the call permit inside the future so readiness never
            // reserves one (see poll_ready); held for the whole call to
            // enforce backpressure.
            let _permit = semaphore
                .acquire_owned()
                .await
                .map_err(|_| CamelError::ProcessorError("cxf producer semaphore closed".into()))?;
            debug!(
                address = %redact_url(address.as_deref().unwrap_or("")),
                operation = %configured_operation,
                correlation_id = %correlation_id,
                "CXF producer call started"
            );
            let channel = pool
                .get_channel()
                .await
                .map_err(|e| CamelError::ProcessorError(format!("CXF channel error: {e}")))?;

            let body = Self::body_to_bytes(&exchange.input.body)?;

            let operation = exchange
                .input
                .header("CamelCxfOperation")
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(|| configured_operation.clone());

            let timeout_ms = exchange
                .input
                .header("CamelCxfTimeoutMs")
                .and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()))
                .or(configured_timeout_ms)
                .unwrap_or(0);

            // The wire field is `uint64`, but the bridge normalizes it through
            // a Java `long` and its dispatch path is bounded by a 32-bit
            // timeout. Reject an out-of-range value before building the
            // request so the caller gets a deterministic error instead of a
            // bridge-side INVALID_ARGUMENT. A legacy `-1` decodes to
            // `u64::MAX` and is caught by the same check; `0` means "use the
            // bridge default" and passes through unchanged.
            if timeout_ms > 2_147_483_647 {
                return Err(CamelError::ProcessorError(
                    "cxf timeout_ms exceeds 2147483647".to_string(),
                ));
            }

            let mut headers: HashMap<String, String> = HashMap::new();
            if let Some(soap_action) = exchange
                .input
                .header("CamelCxfSoapAction")
                .and_then(|v| v.as_str().map(str::to_string))
            {
                headers.insert("soapAction".to_string(), soap_action);
            }

            // CXF-014: MTOM scaffold — add multipart/related Content-Type when enabled.
            // TODO(CXF-014): full MTOM multipart encoding not yet implemented
            if mtom_enabled {
                let ct = attachment_content_type
                    .as_deref()
                    .unwrap_or("multipart/related; type=\"application/xop+xml\"");
                headers.insert("content-type".to_string(), ct.to_string());
                headers
                    .entry("soapAction".to_string())
                    .or_insert_with(|| configured_operation.clone());
            }

            let endpoint_addr = address.unwrap_or_default();
            let request = SoapRequest {
                wsdl_path,
                address: endpoint_addr.clone(),
                service_name,
                port_name,
                operation: operation.clone(),
                payload: body,
                headers,
                timeout_ms,
                security_profile: profile_name.clone(),
            };

            let mut client = cxf_bridge_client(channel);
            let response = match client.invoke(request).await {
                Ok(r) => r.into_inner(),
                Err(status) if is_transport_status(&status) => {
                    // A transport error may follow a transmitted request, so this
                    // send must never be replayed. Recovery is bookkeeping for
                    // FUTURE explicit sends only: compute the request from typed
                    // evidence, record it, execute it, and surface this failure.
                    let key = CxfBridgePool::slot_key();
                    let first = recovery_request(true, None);
                    if let Some(rec) = recorder.as_ref() {
                        rec.lock().await.push(first);
                    }
                    let refresh_result = apply_recovery(&pool, &key, first).await;
                    let second = recovery_request(true, Some(&refresh_result));
                    let mut refresh_failure = None;
                    if second != RecoveryRequest::None {
                        if let Some(rec) = recorder.as_ref() {
                            rec.lock().await.push(second);
                        }
                        let _ = apply_recovery(&pool, &key, second).await;
                        refresh_failure = refresh_result.as_ref().err();
                    }
                    return Err(transport_failure_error(
                        status,
                        &endpoint_addr,
                        refresh_failure,
                    ));
                }
                Err(status) => {
                    return Err(CamelError::ProcessorError(format!(
                        "CXF gRPC invoke error: {status}"
                    )));
                }
            };

            if response.fault {
                return Err(CamelError::ProcessorError(
                    CxfError::Fault {
                        code: response.fault_code,
                        message: response.fault_string,
                        endpoint: endpoint_addr,
                    }
                    .to_string(),
                ));
            }

            debug!(operation = %operation, "CXF SOAP invocation completed");

            exchange.input.body = Body::Bytes(response.payload.into());

            apply_response_header_mapping(&mut exchange, response.headers);

            Ok(exchange)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::{BridgeSlot, CxfBridgePool};
    use camel_component_api::Message;
    use camel_component_api::StreamBody;
    use camel_component_api::test_support::PanicRuntimeObservability;
    use futures::stream;
    use std::sync::Arc;
    fn test_rt() -> std::sync::Arc<dyn camel_component_api::RuntimeObservability> {
        std::sync::Arc::new(PanicRuntimeObservability)
    }
    use tokio::sync::Mutex;
    use tokio::sync::watch;

    fn test_pool() -> Arc<CxfBridgePool> {
        let pool_config = crate::config::CxfPoolConfig {
            profiles: vec![],
            max_bridges: 1,
            bridge_start_timeout_ms: 5_000,
            health_check_interval_ms: 5_000,
            bridge_cache_dir: None,
            version: "0.1.0".to_string(),
            bind_address: None,
            listener_tls: None,
            reconnect: Default::default(),
        };
        Arc::new(crate::pool::CxfBridgePool::from_config(pool_config).unwrap())
    }

    #[test]
    fn producer_new() {
        let pool = test_pool();
        let producer = CxfProducer::new(
            pool,
            "baleares".to_string(),
            "/wsdl/hello.wsdl".to_string(),
            "HelloService".to_string(),
            "HelloPort".to_string(),
            Some("http://localhost:8080/service".to_string()),
            "sayHello".to_string(),
            None,
            false,
            None,
            test_rt(),
        );
        assert_eq!(producer.operation, "sayHello");
        assert_eq!(producer.profile_name, "baleares");
        assert!(!producer.mtom_enabled);
    }

    #[test]
    fn test_poll_ready_no_slot() {
        let pool = test_pool();
        let mut producer = CxfProducer::new(
            pool,
            "test".to_string(),
            "/wsdl/hello.wsdl".to_string(),
            "Svc".to_string(),
            "Port".to_string(),
            None,
            "op".to_string(),
            None,
            false,
            None,
            test_rt(),
        );
        let mut cx = Context::from_waker(futures::task::noop_waker_ref());
        let poll = producer.poll_ready(&mut cx);
        assert!(matches!(poll, Poll::Ready(Ok(()))));
    }

    fn producer_with_bridge_state(state: BridgeState) -> CxfProducer {
        let pool = test_pool();
        let (state_tx, state_rx) = watch::channel(state);
        let slot = BridgeSlot {
            key: CxfBridgePool::slot_key(),
            configured_profiles: vec![],
            bind_address: None,
            listener_tls: None,
            state_rx,
            state_tx,
            process: Arc::new(tokio::sync::Mutex::new(None)),
            health_monitor_handle: Arc::new(tokio::sync::Mutex::new(None)),
        };
        pool.insert_slot_for_test(CxfBridgePool::slot_key(), slot);

        CxfProducer::new(
            pool,
            "test".to_string(),
            "/wsdl/hello.wsdl".to_string(),
            "Svc".to_string(),
            "Port".to_string(),
            None,
            "op".to_string(),
            None,
            false,
            None,
            test_rt(),
        )
    }

    #[tokio::test]
    async fn poll_ready_ready_state_ok_without_permit() {
        let channel =
            tonic::transport::Endpoint::from_static("http://127.0.0.1:50051").connect_lazy();
        let mut producer = producer_with_bridge_state(BridgeState::Ready { channel });

        let mut cx = Context::from_waker(futures::task::noop_waker_ref());
        assert!(matches!(producer.poll_ready(&mut cx), Poll::Ready(Ok(()))));
        // poll_ready must not consume the sole call permit.
        assert_eq!(producer.semaphore.available_permits(), 1);
    }

    #[tokio::test]
    async fn poll_ready_starting_returns_pending() {
        for state in [
            BridgeState::Starting,
            BridgeState::Restarting {
                attempt: 1,
                next_at: std::time::Instant::now(),
            },
        ] {
            let mut producer = producer_with_bridge_state(state.clone());

            let mut cx = Context::from_waker(futures::task::noop_waker_ref());
            let poll = producer.poll_ready(&mut cx);
            assert!(
                matches!(poll, Poll::Pending),
                "expected Pending for {state:?}"
            );
        }
    }

    #[tokio::test]
    async fn poll_ready_degraded_and_stopped_error() {
        let mut producer = producer_with_bridge_state(BridgeState::Degraded("x".to_string()));
        let mut cx = Context::from_waker(futures::task::noop_waker_ref());
        match producer.poll_ready(&mut cx) {
            Poll::Ready(Err(e)) => assert!(e.to_string().contains("degraded")),
            other => panic!("expected Ready(Err), got: {other:?}"),
        }

        let mut producer = producer_with_bridge_state(BridgeState::Stopped);
        match producer.poll_ready(&mut cx) {
            Poll::Ready(Err(e)) => assert!(e.to_string().contains("stopped")),
            other => panic!("expected Ready(Err), got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn call_blocks_on_semaphore_until_release() {
        let channel =
            tonic::transport::Endpoint::from_static("http://127.0.0.1:50051").connect_lazy();
        let mut producer = producer_with_bridge_state(BridgeState::Ready { channel });

        // Hold the sole permit externally: the call future must not be able
        // to acquire it until it is released.
        let permit = Arc::clone(&producer.semaphore)
            .try_acquire_owned()
            .expect("sole permit must be free for the blocking test");

        let mut fut = producer.call(Exchange::new(Message::new(Body::Text("x".to_string()))));
        let mut cx = Context::from_waker(futures::task::noop_waker_ref());
        assert!(
            fut.as_mut().poll(&mut cx).is_pending(),
            "call must pend while the sole permit is held elsewhere"
        );

        drop(permit);
        // The next poll completes acquisition and proceeds into channel
        // resolution and invoke (which pends on the absent bridge). A permit
        // count of zero proves the future got past acquisition; the invoke
        // result itself is not under test.
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        assert_eq!(
            producer.semaphore.available_permits(),
            0,
            "call future must now hold the permit (past acquisition)"
        );
    }

    #[test]
    fn body_text_to_bytes() {
        let b = CxfProducer::body_to_bytes(&Body::Text("hello".to_string())).unwrap();
        assert_eq!(b, b"hello");
    }

    #[test]
    fn body_xml_to_bytes() {
        let b = CxfProducer::body_to_bytes(&Body::Xml("<root/>".to_string())).unwrap();
        assert_eq!(b, b"<root/>");
    }

    #[test]
    fn body_bytes_to_bytes() {
        let b = CxfProducer::body_to_bytes(&Body::Bytes(bytes::Bytes::from("raw"))).unwrap();
        assert_eq!(b, b"raw");
    }

    #[test]
    fn body_json_to_bytes() {
        let b = CxfProducer::body_to_bytes(&Body::Json(serde_json::json!({"key": "val"}))).unwrap();
        assert_eq!(b, b"{\"key\":\"val\"}");
    }

    #[test]
    fn body_empty_to_bytes() {
        let b = CxfProducer::body_to_bytes(&Body::Empty).unwrap();
        assert!(b.is_empty());
    }

    #[test]
    fn body_stream_returns_error() {
        let s = stream::empty::<Result<bytes::Bytes, CamelError>>();
        let body = Body::Stream(StreamBody {
            stream: Arc::new(Mutex::new(Some(Box::pin(s)))),
            metadata: Default::default(),
        });
        let err = CxfProducer::body_to_bytes(&body).unwrap_err();
        assert!(err.to_string().contains("Stream"));
    }

    // ── cxf-typed-transport-errors: recovery seam ───────────────────────────

    #[test]
    fn recovery_request_no_request_for_non_qualifying() {
        assert_eq!(recovery_request(false, None), RecoveryRequest::None);
        assert_eq!(
            recovery_request(false, Some(&Ok(()))),
            RecoveryRequest::None
        );
    }

    #[test]
    fn recovery_request_exactly_one_refresh_for_qualifying() {
        assert_eq!(recovery_request(true, None), RecoveryRequest::RefreshSlot);
        assert_eq!(recovery_request(true, Some(&Ok(()))), RecoveryRequest::None);
    }

    #[test]
    fn recovery_request_restart_only_on_refresh_failure() {
        let refresh_err = Err(CxfError::Bridge {
            message: "no slot".into(),
            slot_key: "cxf".into(),
            source: None,
        });
        assert_eq!(
            recovery_request(true, Some(&refresh_err)),
            RecoveryRequest::RestartSlot
        );
    }

    #[tokio::test]
    async fn apply_recovery_restart_request_makes_slot_restarting() {
        let channel =
            tonic::transport::Endpoint::from_static("http://127.0.0.1:50051").connect_lazy();
        let producer = producer_with_bridge_state(BridgeState::Ready { channel });
        let key = CxfBridgePool::slot_key();
        let pool = Arc::clone(&producer.pool);

        apply_recovery(&pool, &key, RecoveryRequest::RestartSlot)
            .await
            .expect("restart request must succeed");

        let slot = pool.slots.get(&key).expect("slot inserted");
        let state = slot.state_rx.borrow().clone();
        assert!(
            matches!(state, BridgeState::Restarting { attempt: 0, .. }),
            "expected Restarting with attempt 0, got {state:?}"
        );
    }

    #[tokio::test]
    async fn apply_recovery_refresh_without_process_is_ok_and_leaves_state() {
        let channel =
            tonic::transport::Endpoint::from_static("http://127.0.0.1:50051").connect_lazy();
        let producer = producer_with_bridge_state(BridgeState::Ready { channel });
        let key = CxfBridgePool::slot_key();
        let pool = Arc::clone(&producer.pool);

        let result = apply_recovery(&pool, &key, RecoveryRequest::RefreshSlot).await;
        assert!(
            result.is_ok(),
            "refresh with no process must be Ok, got: {result:?}"
        );

        let slot = pool.slots.get(&key).expect("slot inserted");
        let state = slot.state_rx.borrow().clone();
        assert!(
            matches!(state, BridgeState::Ready { .. }),
            "state must remain Ready, got {state:?}"
        );
    }

    #[tokio::test]
    async fn apply_recovery_refresh_missing_slot_is_err() {
        let pool = test_pool();
        let key = CxfBridgePool::slot_key();

        let err = apply_recovery(&pool, &key, RecoveryRequest::RefreshSlot)
            .await
            .expect_err("refresh without a slot must fail");

        assert!(
            err.to_string().contains("no slot for key"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn transport_failure_error_chain_reaches_typed_transport_then_status() {
        let err = transport_failure_error(
            tonic::Status::unavailable("connection dropped"),
            "http://admin:s3cret@soap.example.com:9000/OrderService",
            None,
        );

        let outer_message = match &err {
            CamelError::ProcessorErrorWithSource(message, _) => message.clone(),
            other => panic!("expected ProcessorErrorWithSource, got {other:?}"),
        };
        assert!(
            outer_message.contains("transport error"),
            "unexpected outer message: {outer_message}"
        );
        assert!(
            !outer_message.contains("s3cret"),
            "outer message must not leak userinfo: {outer_message}"
        );

        let hop1 = std::error::Error::source(&err).expect("hop 1 outer Arc node");
        let hop2 = std::error::Error::source(hop1).expect("hop 2 CxfError::Transport");
        let transport = hop2
            .downcast_ref::<CxfError>()
            .expect("hop 2 must downcast to CxfError");
        match transport {
            CxfError::Transport { endpoint, .. } => {
                assert_eq!(endpoint, "http://***@soap.example.com:9000/OrderService");
            }
            other => panic!("expected CxfError::Transport, got {other:?}"),
        }

        let hop3 = std::error::Error::source(hop2).expect("hop 3 tonic::Status");
        let status = hop3
            .downcast_ref::<tonic::Status>()
            .expect("hop 3 must downcast to tonic::Status");
        assert_eq!(status.code(), tonic::Code::Unavailable);
    }

    // ── bd rc-emsvi: SOAP address redaction for safe logging ────────────────

    #[test]
    fn redact_url_strips_userinfo_with_password() {
        assert_eq!(
            redact_url("http://admin:s3cret@soap.example.com:9000/OrderService"),
            "http://***@soap.example.com:9000/OrderService"
        );
    }

    #[test]
    fn redact_url_strips_userinfo_without_password() {
        assert_eq!(
            redact_url("http://admin@soap.example.com:9000/OrderService"),
            "http://***@soap.example.com:9000/OrderService"
        );
    }

    #[test]
    fn redact_url_passes_clean_address_unchanged() {
        assert_eq!(
            redact_url("http://soap.example.com:9000/OrderService"),
            "http://soap.example.com:9000/OrderService"
        );
    }

    #[test]
    fn redact_url_drops_query_and_fragment() {
        assert_eq!(
            redact_url("http://soap.example.com:9000/Service?user=a&token=t#frag"),
            "http://soap.example.com:9000/Service?[redacted]#[redacted]"
        );
    }

    /// Spec cross-surface identity fixture (cxf surface): the component
    /// `redact_url` delegates to `camel_api::redact::redact_url`, so both
    /// surfaces must return the same bytes on the same input.
    #[test]
    fn redact_url_shared_fixture_pin() {
        let raw = "http://soap.example.com:9000/Service?token=secret";
        assert_eq!(
            camel_api::redact::redact_url(raw),
            "http://soap.example.com:9000/Service?[redacted]"
        );
        assert_eq!(redact_url(raw), camel_api::redact::redact_url(raw));
    }

    /// The log site maps an unset address to `""` before redaction; the
    /// helper must keep the empty string empty (no sentinel noise).
    #[test]
    fn redact_url_empty_address_stays_empty() {
        assert_eq!(redact_url(""), "");
    }

    // ── http-content-type-provenance: response mapping clears the marker ────

    fn exchange_with_marker() -> Exchange {
        let mut exchange = Exchange::new(Message::new(Body::Text("x".to_string())));
        exchange.set_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED, Value::Bool(true));
        exchange
    }

    #[test]
    fn cxf_response_mapping_clears_marker_on_ct() {
        let mut exchange = exchange_with_marker();

        apply_response_header_mapping(
            &mut exchange,
            [
                ("Content-Type".to_string(), "text/xml".to_string()),
                ("X-Other".to_string(), "v".to_string()),
            ],
        );

        assert_eq!(
            exchange.property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED),
            None,
            "mapping a Content-Type response header must clear the inherited marker"
        );
        assert_eq!(
            exchange
                .input
                .header("Content-Type")
                .and_then(|v| v.as_str()),
            Some("text/xml"),
            "the mapped Content-Type header must remain on the input message"
        );
    }

    #[test]
    fn cxf_response_mapping_keeps_marker_on_other_headers() {
        let mut exchange = exchange_with_marker();

        apply_response_header_mapping(&mut exchange, [("X-Other".to_string(), "v".to_string())]);

        assert_eq!(
            exchange.property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED),
            Some(&Value::Bool(true)),
            "mapping headers without Content-Type must not clear the marker"
        );
    }
}
