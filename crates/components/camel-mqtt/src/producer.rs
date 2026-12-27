// MQTT Producer: publishes messages to a broker topic as a Tower Service.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout_at};
use tokio_util::sync::CancellationToken;
use tower::Service;
use tracing::warn;

use camel_api::{Body, CamelError, Exchange, Value};
use camel_component_api::{NetworkRetryPolicy, RuntimeObservability};
use rumqttc::{
    AsyncClient, MqttOptions, NetworkOptions, PublishNoticeError, PublishOptions, PublishResult,
    QoS,
};

use crate::client_id::build_client_id_with_override;
use crate::config::{MqttBrokerConfig, MqttEndpointConfig, check_payload_len};
use crate::headers::{CAMEL_MQTT_QOS, CAMEL_MQTT_RETAIN, CAMEL_MQTT_TOPIC};

const MAX_INFLIGHT: usize = 16;

/// Record exactly one producer publish observation on `rt`: the lever-gated
/// `mqtt:publish` operation (success/failure) and, on failure, the
/// never-gated error family entry.
pub(crate) fn record_publish(rt: &dyn RuntimeObservability, failed: bool) {
    rt.component_metrics("mqtt").observe("publish", failed);
}

pub fn validate_publish_topic(topic: &str) -> Result<(), CamelError> {
    if topic.contains('+') || topic.contains('#') {
        return Err(CamelError::Config(format!(
            "mqtt producer: topic must not contain wildcards (+, #): {topic}"
        )));
    }
    Ok(())
}

/// Resolve outbound QoS from an optional CamelMqttQos header, falling back to the
/// configured default. Explicit header values are validated: "0"/"1"/"2" accepted;
/// anything else rejected (no silent fallback).
fn resolve_outbound_qos(header: Option<&str>, default: QoS) -> Result<QoS, CamelError> {
    match header {
        Some("0") => Ok(QoS::AtMostOnce),
        Some("1") => Ok(QoS::AtLeastOnce),
        Some("2") => Ok(QoS::ExactlyOnce),
        Some(v) => Err(CamelError::Config(format!(
            "mqtt producer: invalid CamelMqttQos header '{v}' (expected 0, 1, or 2)"
        ))),
        None => Ok(default),
    }
}

fn confirmation_timeout_error(topic: &str, publish_ack_timeout_ms: u64) -> CamelError {
    CamelError::ProcessorError(format!(
        "mqtt producer: publish not confirmed within {publish_ack_timeout_ms}ms: no PUBACK/PUBCOMP from broker (topic '{topic}')"
    ))
}

/// Assess a tracked publish result against the shared deadline and the resolved QoS.
///
/// Deadline-first: once `now >= deadline`, the bounded wait has failed regardless of
/// what the inner result was (a ready success and a ready error both land here). Only
/// before the deadline is the protocol variant or notice error interpreted.
fn assess_confirmation(
    now: Instant,
    deadline: Instant,
    result: Result<PublishResult, PublishNoticeError>,
    qos: QoS,
    topic: &str,
    publish_ack_timeout_ms: u64,
) -> Result<(), CamelError> {
    if now >= deadline {
        return Err(confirmation_timeout_error(topic, publish_ack_timeout_ms));
    }
    match result {
        Ok(PublishResult::Qos1(_)) if qos == QoS::AtLeastOnce => Ok(()),
        Ok(PublishResult::Qos2Completed(_)) if qos == QoS::ExactlyOnce => Ok(()),
        Ok(got) => {
            let n = match qos {
                QoS::AtMostOnce => 0,
                QoS::AtLeastOnce => 1,
                QoS::ExactlyOnce => 2,
            };
            Err(CamelError::ProcessorError(format!(
                "mqtt producer: publish not confirmed: broker returned {got:?} for QoS {n} publish (topic '{topic}')"
            )))
        }
        Err(e) => Err(CamelError::ProcessorError(format!(
            "mqtt producer: publish not confirmed: {e}"
        ))),
    }
}

/// Convert a Body to bytes for publishing (mirrors camel-jms producer).
fn body_to_bytes(body: &Body) -> Result<Vec<u8>, CamelError> {
    match body {
        Body::Text(s) => Ok(s.as_bytes().to_vec()),
        Body::Xml(s) => Ok(s.as_bytes().to_vec()),
        Body::Bytes(b) => Ok(b.to_vec()),
        Body::Json(v) => serde_json::to_vec(v)
            .map_err(|e| CamelError::ProcessorError(format!("JSON error: {e}"))),
        Body::Empty => Ok(vec![]),
        Body::Stream(_) => Err(CamelError::ProcessorError(
            "Body::Stream must be materialized before sending to MQTT".into(),
        )),
        _ => Err(CamelError::ProcessorError(
            "unsupported body type for MQTT producer".into(),
        )),
    }
}

struct DriverHandle {
    cancel: CancellationToken,
    handle: JoinHandle<()>,
}

impl Drop for DriverHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.handle.abort();
    }
}

#[derive(Clone)]
pub struct MqttProducer {
    client: AsyncClient,
    config: MqttEndpointConfig,
    semaphore: Arc<Semaphore>,
    _driver: Arc<DriverHandle>,
    rt: Arc<dyn RuntimeObservability>,
}

impl MqttProducer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: MqttEndpointConfig,
        broker: MqttBrokerConfig,
        uri: &str,
        client_id_prefix: &str,
        route_id: Option<&str>,
        fallback_reconnect: NetworkRetryPolicy,
        rt: Arc<dyn RuntimeObservability>,
    ) -> Result<Self, CamelError> {
        let (host, port) = broker.host_port()?;
        let route_component = route_id.unwrap_or("producer");
        let client_id = build_client_id_with_override(
            client_id_prefix,
            route_component,
            uri,
            config.client_id_override.as_deref(),
        );

        let mut mqtt_opts = MqttOptions::new(&client_id, (host, port));
        mqtt_opts.set_keep_alive(config.keep_alive_secs as u16);
        mqtt_opts.set_clean_session(config.clean_session);

        if let (Some(user), Some(pass)) = (&broker.username, &broker.password) {
            mqtt_opts.set_credentials(user, pass.as_bytes().to_vec());
        }

        #[cfg(feature = "tls")]
        if broker.is_tls() {
            let tls_config = crate::tls::build_tls_config(broker.tls_ca_cert.as_deref())?;
            mqtt_opts.set_transport(rumqttc::Transport::tls_with_config(tls_config));
        }
        #[cfg(not(feature = "tls"))]
        if broker.is_tls() {
            return Err(CamelError::Config(
                "mqtt: mqtts:// requires the 'tls' feature on camel-component-mqtt".into(),
            ));
        }

        let (client, mut eventloop) = AsyncClient::builder(mqtt_opts)
            .capacity(MAX_INFLIGHT)
            .build();

        let mut net_opts = NetworkOptions::new();
        net_opts.set_connection_timeout(10);
        eventloop.set_network_options(net_opts);

        let reconnect = config.effective_reconnect(&fallback_reconnect);
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        let handle = tokio::spawn(async move {
            let mut attempt: u32 = 0;
            loop {
                tokio::select! {
                    biased;
                    _ = cancel_clone.cancelled() => break,
                    result = eventloop.poll() => {
                        if let Err(e) = result {
                            // CORRECTION APPLIED: warn! (not error!) — this is a retried
                            // transient connection error; warn! needs no log-policy annotation
                            // and the producer driver has no runtime for a replacement signal.
                            warn!(error = %e, "MQTT producer EventLoop error; will retry");
                            let delay = reconnect.delay_for(attempt);
                            attempt = attempt.saturating_add(1);
                            tokio::select! {
                                biased;
                                _ = cancel_clone.cancelled() => break,
                                _ = tokio::time::sleep(delay) => {}
                            }
                        } else {
                            attempt = 0;
                        }
                    }
                }
            }
        });

        Ok(Self {
            client,
            config,
            semaphore: Arc::new(Semaphore::new(MAX_INFLIGHT)),
            _driver: Arc::new(DriverHandle { cancel, handle }),
            rt,
        })
    }

    #[cfg(test)]
    fn available_permits(&self) -> usize {
        self.semaphore.available_permits()
    }

    #[cfg(test)]
    fn probe_channel_full(&self, topic: &str) -> Result<(), rumqttc::ClientError> {
        self.client
            .try_publish(topic, "", PublishOptions::new(QoS::AtMostOnce))
    }
}

impl Service<Exchange> for MqttProducer {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        // Backpressure enforced in call() via semaphore acquire.
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, exchange: Exchange) -> Self::Future {
        let client = self.client.clone();
        let config = self.config.clone();
        let semaphore = self.semaphore.clone();
        let rt = self.rt.clone();

        if !config.confirm_publish {
            return Box::pin(async move {
                let outcome = async move {
                    let _permit = semaphore
                        .acquire()
                        .await
                        .map_err(|e| CamelError::ProcessorError(e.to_string()))?;

                    let topic = exchange
                        .input
                        .header(CAMEL_MQTT_TOPIC)
                        .and_then(Value::as_str)
                        .map(|s| s.to_string())
                        .or_else(|| config.publish_topic.clone())
                        .ok_or_else(|| {
                            CamelError::Config(
                                "mqtt producer: no topic — set URI path or CamelMqttTopic header"
                                    .into(),
                            )
                        })?;

                    validate_publish_topic(&topic)?;

                    let qos = resolve_outbound_qos(
                        exchange
                            .input
                            .header(CAMEL_MQTT_QOS)
                            .and_then(Value::as_str),
                        config.qos.to_rumqttc(),
                    )?;

                    let retain = match exchange
                        .input
                        .header(CAMEL_MQTT_RETAIN)
                        .and_then(Value::as_str)
                    {
                        Some("true") => true,
                        Some("false") => false,
                        _ => config.retain,
                    };

                    let payload = body_to_bytes(&exchange.input.body)?;
                    check_payload_len(payload.len(), config.max_payload_bytes)?;

                    client
                        .publish(topic, payload, PublishOptions::new(qos).retain(retain))
                        .await
                        .map_err(|e| CamelError::ProcessorError(e.to_string()))?;

                    Ok(exchange)
                }
                .await;
                record_publish(&*rt, outcome.is_err());
                outcome
            });
        }

        // Opt-in confirmed-publish path: anchor one shared deadline at call entry,
        // synchronously before the boxed future exists, so task-scheduling delay
        // cannot extend the bound.
        let started = Instant::now();
        let deadline = started + Duration::from_millis(config.publish_ack_timeout_ms);

        // Pure validation/resolution with no await, before any deadline phase.
        let resolved = (|| -> Result<(String, QoS, bool, Vec<u8>), CamelError> {
            let topic = exchange
                .input
                .header(CAMEL_MQTT_TOPIC)
                .and_then(Value::as_str)
                .map(|s| s.to_string())
                .or_else(|| config.publish_topic.clone())
                .ok_or_else(|| {
                    CamelError::Config(
                        "mqtt producer: no topic — set URI path or CamelMqttTopic header".into(),
                    )
                })?;

            validate_publish_topic(&topic)?;

            let qos = resolve_outbound_qos(
                exchange
                    .input
                    .header(CAMEL_MQTT_QOS)
                    .and_then(Value::as_str),
                config.qos.to_rumqttc(),
            )?;

            let retain = match exchange
                .input
                .header(CAMEL_MQTT_RETAIN)
                .and_then(Value::as_str)
            {
                Some("true") => true,
                Some("false") => false,
                _ => config.retain,
            };

            let payload = body_to_bytes(&exchange.input.body)?;
            check_payload_len(payload.len(), config.max_payload_bytes)?;

            Ok((topic, qos, retain, payload))
        })();

        let (topic, qos, retain, payload) = match resolved {
            Ok(resolved) => resolved,
            Err(e) => {
                record_publish(&*rt, true);
                return Box::pin(async move { Err(e) });
            }
        };

        if qos == QoS::AtMostOnce {
            // QoS 0 never waits for a broker acknowledgement.
            return Box::pin(async move {
                let outcome = async move {
                    let _permit = semaphore
                        .acquire()
                        .await
                        .map_err(|e| CamelError::ProcessorError(e.to_string()))?;

                    client
                        .publish(topic, payload, PublishOptions::new(qos).retain(retain))
                        .await
                        .map_err(|e| CamelError::ProcessorError(e.to_string()))?;

                    Ok(exchange)
                }
                .await;
                record_publish(&*rt, outcome.is_err());
                outcome
            });
        }

        let publish_ack_timeout_ms = config.publish_ack_timeout_ms;
        Box::pin(async move {
            let outcome = async move {
                // Permit acquisition, bounded by the shared deadline. The permit is
                // held for the whole confirmed wait and released on drop for error paths.
                let _permit = match timeout_at(deadline, semaphore.acquire()).await {
                    Err(_elapsed) => {
                        return Err(confirmation_timeout_error(&topic, publish_ack_timeout_ms));
                    }
                    Ok(inner) => {
                        // Expiry check first: a late result (permit or error) is the
                        // bounded-wait failure, not a phase outcome.
                        if Instant::now() >= deadline {
                            return Err(confirmation_timeout_error(&topic, publish_ack_timeout_ms));
                        }
                        inner.map_err(|e| CamelError::ProcessorError(e.to_string()))?
                    }
                };

                // Channel admission, bounded by the shared deadline.
                let notice = match timeout_at(
                    deadline,
                    client.publish_tracked(
                        topic.as_str(),
                        payload,
                        PublishOptions::new(qos).retain(retain),
                    ),
                )
                .await
                {
                    Err(_elapsed) => {
                        // The send may still have completed concurrently; delivery is unknown.
                        return Err(confirmation_timeout_error(&topic, publish_ack_timeout_ms));
                    }
                    Ok(inner) => {
                        // Expiry check first; dropping the notice is safe because the
                        // publish may already have been admitted.
                        if Instant::now() >= deadline {
                            return Err(confirmation_timeout_error(&topic, publish_ack_timeout_ms));
                        }
                        inner.map_err(|e| CamelError::ProcessorError(e.to_string()))?
                    }
                };

                // Broker confirmation, bounded by the shared deadline.
                let result = match timeout_at(deadline, notice.wait_async()).await {
                    Err(_elapsed) => {
                        return Err(confirmation_timeout_error(&topic, publish_ack_timeout_ms));
                    }
                    Ok(inner) => inner,
                };

                assess_confirmation(
                    Instant::now(),
                    deadline,
                    result,
                    qos,
                    &topic,
                    publish_ack_timeout_ms,
                )?;

                Ok(exchange)
            }
            .await;
            record_publish(&*rt, outcome.is_err());
            outcome
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::net::SocketAddr;
    use std::task::Waker;

    use camel_api::Message;
    use camel_component_api::test_support::{
        NoopRuntimeObservability, RecordingRuntimeObservability,
    };
    use rumqttc::{PubAck, PubComp};
    use tokio::task::JoinHandle;

    use crate::test_broker::{AckGate, ProducerBroker, ProducerScript, ReceivedPublish};

    const TEST_TIMEOUT: Duration = Duration::from_secs(10);

    async fn make_producer(
        broker_addr: SocketAddr,
        confirm_publish: bool,
        publish_ack_timeout_ms: u64,
    ) -> MqttProducer {
        make_producer_with_rt(
            broker_addr,
            confirm_publish,
            publish_ack_timeout_ms,
            Arc::new(NoopRuntimeObservability),
        )
        .await
    }

    async fn make_producer_with_rt(
        broker_addr: SocketAddr,
        confirm_publish: bool,
        publish_ack_timeout_ms: u64,
        rt: Arc<dyn RuntimeObservability>,
    ) -> MqttProducer {
        let config = MqttEndpointConfig {
            broker_name: "b".into(),
            publish_topic: None,
            confirm_publish,
            publish_ack_timeout_ms,
            ..Default::default()
        };
        let broker = MqttBrokerConfig {
            url: format!("mqtt://{broker_addr}"),
            username: None,
            password: None,
            tls_ca_cert: None,
        };
        MqttProducer::new(
            config,
            broker,
            "mqtt://b",
            "camel",
            None,
            NetworkRetryPolicy::default(),
            rt,
        )
        .expect("producer construction")
    }

    fn exchange_for(topic: &str, qos: Option<&str>) -> Exchange {
        let mut exchange = Exchange::new(Message::new("payload"));
        exchange
            .input
            .set_header(CAMEL_MQTT_TOPIC.to_string(), Value::String(topic.into()));
        if let Some(qos) = qos {
            exchange
                .input
                .set_header(CAMEL_MQTT_QOS.to_string(), Value::String(qos.into()));
        }
        exchange
    }

    async fn wait_until_bounded(mut condition: impl FnMut() -> bool, label: &str) {
        let wait = async move {
            loop {
                if condition() {
                    return;
                }
                tokio::task::yield_now().await;
            }
        };
        match tokio::time::timeout(TEST_TIMEOUT, wait).await {
            Ok(()) => {}
            Err(_) => panic!("{label}: timed out waiting for broker state"),
        }
    }

    async fn abort_broker(mut handle: JoinHandle<Result<(), String>>) {
        handle.abort();
        let outcome = tokio::time::timeout(TEST_TIMEOUT, &mut handle).await;
        assert!(outcome.is_ok(), "broker task must stop after abort");
    }

    #[test]
    fn assess_confirmation_rejects_everything_after_deadline() {
        let base = Instant::now();
        let deadline = base + Duration::from_millis(250);
        let cases = [
            (deadline, Ok(PublishResult::Qos1(PubAck::new(1)))),
            (
                deadline + Duration::from_millis(1),
                Ok(PublishResult::Qos1(PubAck::new(1))),
            ),
            (deadline, Err(PublishNoticeError::SessionReset)),
            (
                deadline + Duration::from_millis(1),
                Err(PublishNoticeError::SessionReset),
            ),
        ];
        for (now, result) in cases {
            let err =
                assess_confirmation(now, deadline, result, QoS::AtLeastOnce, "sensors/temp", 250)
                    .expect_err("nothing is accepted at or after the deadline");
            assert!(
                err.to_string().contains("publish not confirmed within"),
                "unexpected error: {err}"
            );
        }
    }

    #[test]
    fn assess_confirmation_accepts_matching_variant_before_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_millis(250);
        assert!(
            assess_confirmation(
                now,
                deadline,
                Ok(PublishResult::Qos1(PubAck::new(1))),
                QoS::AtLeastOnce,
                "sensors/temp",
                250,
            )
            .is_ok()
        );
        assert!(
            assess_confirmation(
                now,
                deadline,
                Ok(PublishResult::Qos2Completed(PubComp::new(1))),
                QoS::ExactlyOnce,
                "sensors/temp",
                250,
            )
            .is_ok()
        );
    }

    #[test]
    fn assess_confirmation_rejects_mismatched_variant() {
        let now = Instant::now();
        let deadline = now + Duration::from_millis(250);

        let err = assess_confirmation(
            now,
            deadline,
            Ok(PublishResult::Qos1(PubAck::new(1))),
            QoS::ExactlyOnce,
            "sensors/temp",
            250,
        )
        .expect_err("QoS 1 ack must not confirm a QoS 2 publish");
        assert!(
            err.to_string().contains("broker returned"),
            "unexpected error: {err}"
        );
        assert!(
            err.to_string().contains("for QoS 2 publish"),
            "unexpected error: {err}"
        );

        let err = assess_confirmation(
            now,
            deadline,
            Ok(PublishResult::Qos2Completed(PubComp::new(1))),
            QoS::AtLeastOnce,
            "sensors/temp",
            250,
        )
        .expect_err("QoS 2 completion must not confirm a QoS 1 publish");
        assert!(
            err.to_string().contains("for QoS 1 publish"),
            "unexpected error: {err}"
        );

        let err = assess_confirmation(
            now,
            deadline,
            Ok(PublishResult::Qos0Flushed),
            QoS::AtLeastOnce,
            "sensors/temp",
            250,
        )
        .expect_err("QoS 0 flush must not confirm a QoS 1 publish");
        assert!(
            err.to_string().contains("broker returned"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn assess_confirmation_maps_notice_error_before_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_millis(250);
        for error in [PublishNoticeError::SessionReset, PublishNoticeError::Recv] {
            let err = assess_confirmation(
                now,
                deadline,
                Err(error),
                QoS::AtLeastOnce,
                "sensors/temp",
                250,
            )
            .expect_err("notice errors must be mapped");
            assert!(
                err.to_string().contains("publish not confirmed: "),
                "unexpected error: {err}"
            );
        }
    }

    #[test]
    fn producer_rejects_wildcard_topic() {
        assert!(validate_publish_topic("sensors/#").is_err());
        assert!(validate_publish_topic("sensors/+/temp").is_err());
        assert!(validate_publish_topic("sensors/temp").is_ok());
    }

    #[test]
    fn outbound_qos_resolution() {
        assert_eq!(
            resolve_outbound_qos(Some("0"), QoS::AtLeastOnce).unwrap(),
            QoS::AtMostOnce
        );
        assert_eq!(
            resolve_outbound_qos(Some("1"), QoS::AtMostOnce).unwrap(),
            QoS::AtLeastOnce
        );
        assert_eq!(
            resolve_outbound_qos(Some("2"), QoS::AtMostOnce).unwrap(),
            QoS::ExactlyOnce
        );
        assert!(resolve_outbound_qos(Some("9"), QoS::AtLeastOnce).is_err());
        assert!(resolve_outbound_qos(Some("high"), QoS::AtLeastOnce).is_err());
        assert_eq!(
            resolve_outbound_qos(None, QoS::ExactlyOnce).unwrap(),
            QoS::ExactlyOnce
        );
    }

    #[test]
    fn payload_limit_rejects_oversized() {
        assert!(matches!(
            check_payload_len(100, 50),
            Err(CamelError::StreamLimitExceeded(_))
        ));
        assert!(check_payload_len(50, 50).is_ok());
    }

    #[test]
    fn body_text_to_bytes() {
        let b = body_to_bytes(&Body::Text("hello".to_string())).unwrap();
        assert_eq!(b, b"hello");
    }

    #[test]
    fn body_empty_to_bytes() {
        let b = body_to_bytes(&Body::Empty).unwrap();
        assert!(b.is_empty());
    }

    #[test]
    fn body_bytes_to_bytes() {
        let b = body_to_bytes(&Body::Bytes(bytes::Bytes::from_static(&[1, 2, 3]))).unwrap();
        assert_eq!(b, vec![1, 2, 3]);
    }

    #[test]
    fn body_xml_to_bytes() {
        let b = body_to_bytes(&Body::Xml("<root/>".to_string())).unwrap();
        assert_eq!(b, b"<root/>");
    }

    #[test]
    fn body_json_to_bytes() {
        let val = serde_json::json!({"key": "value"});
        let b = body_to_bytes(&Body::Json(val)).unwrap();
        assert_eq!(b, br#"{"key":"value"}"#);
    }

    #[tokio::test]
    async fn confirmed_qos1_publish_succeeds_after_puback() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::AckQos1);
        let mut producer = make_producer(broker.addr(), true, 2000).await;

        let result =
            tokio::time::timeout(TEST_TIMEOUT, producer.call(exchange_for("p/t", Some("1"))))
                .await
                .expect("confirmed QoS 1 publish must finish within the test timeout");
        assert!(
            result.is_ok(),
            "awaited PUBACK confirms the publish: {result:?}"
        );

        let publishes = broker.received_publishes();
        assert_eq!(publishes.len(), 1, "broker observes exactly one publish");
        assert!(
            publishes[0].pkid.is_some(),
            "QoS 1 publish carries a packet id: {:?}",
            publishes[0]
        );

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn confirmed_qos1_withheld_puback_times_out() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::WithholdPubAck);
        let mut producer = make_producer(broker.addr(), true, 300).await;

        // Configured 300ms deadline plus a stated 500ms scheduling margin.
        let outer = Duration::from_millis(300 + 500);
        let result = tokio::time::timeout(outer, producer.call(exchange_for("p/t", Some("1"))))
            .await
            .expect("unconfirmed QoS 1 publish must fail within configured timeout plus margin");

        match result {
            Err(CamelError::ProcessorError(message)) => assert_eq!(
                message,
                "mqtt producer: publish not confirmed within 300ms: no PUBACK/PUBCOMP from broker (topic 'p/t')"
            ),
            other => panic!("expected ProcessorError timeout, got {other:?}"),
        }

        wait_until_bounded(
            || broker.received_publishes().len() == 1,
            "withheld puback observed publish",
        )
        .await;
        let publishes = broker.received_publishes();
        assert_eq!(publishes.len(), 1, "broker observes exactly one publish");
        assert_eq!(publishes[0].topic, "p/t");
        assert_eq!(publishes[0].qos, QoS::AtLeastOnce);

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn confirmed_qos2_succeeds_only_after_pubcomp() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::CompleteQos2);
        let mut producer = make_producer(broker.addr(), true, 2000).await;

        let result =
            tokio::time::timeout(TEST_TIMEOUT, producer.call(exchange_for("p/t", Some("2"))))
                .await
                .expect("confirmed QoS 2 publish must finish within the test timeout");
        assert!(
            result.is_ok(),
            "PUBCOMP confirms the QoS 2 publish: {result:?}"
        );

        let publishes = broker.received_publishes();
        assert_eq!(publishes.len(), 1, "broker observes exactly one publish");
        assert_eq!(publishes[0].topic, "p/t");
        assert_eq!(publishes[0].qos, QoS::ExactlyOnce);

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn confirmed_qos2_withheld_pubcomp_times_out() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::PubRecNoPubComp);
        let mut producer = make_producer(broker.addr(), true, 300).await;

        // Configured 300ms deadline plus a stated 500ms scheduling margin.
        let outer = Duration::from_millis(300 + 500);
        let result = tokio::time::timeout(outer, producer.call(exchange_for("p/t", Some("2"))))
            .await
            .expect("unconfirmed QoS 2 publish must fail within configured timeout plus margin");

        wait_until_bounded(
            || {
                let publishes = broker.received_publishes();
                let pubrels = broker.received_pubrels();
                publishes.len() == 1
                    && publishes[0]
                        .pkid
                        .is_some_and(|pkid| pubrels.contains(&pkid))
            },
            "withheld pubcomp observed publish and pubrel",
        )
        .await;

        let publishes = broker.received_publishes();
        let pubrels = broker.received_pubrels();
        assert_eq!(publishes.len(), 1, "broker observes exactly one publish");
        assert_eq!(publishes[0].topic, "p/t");
        assert_eq!(publishes[0].qos, QoS::ExactlyOnce);
        let pkid = publishes[0]
            .pkid
            .expect("QoS 2 publish carries a packet id");
        assert!(
            pubrels.contains(&pkid),
            "client reached PUBREL for pkid {pkid}: {pubrels:?}"
        );

        match result {
            Err(CamelError::ProcessorError(message)) => assert_eq!(
                message,
                "mqtt producer: publish not confirmed within 300ms: no PUBACK/PUBCOMP from broker (topic 'p/t')"
            ),
            other => panic!("expected ProcessorError timeout, got {other:?}"),
        }

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn qos2_publish_answered_with_puback_is_not_success() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::PubAckForQos2);
        let mut producer = make_producer(broker.addr(), true, 2000).await;

        let result =
            tokio::time::timeout(TEST_TIMEOUT, producer.call(exchange_for("p/t", Some("2"))))
                .await
                .expect("mismatched ack must resolve within the test timeout");

        match result {
            Err(CamelError::ProcessorError(message)) => {
                assert!(
                    message
                        .starts_with("mqtt producer: publish not confirmed: broker returned Qos1("),
                    "pinned prefix mismatch: {message}"
                );
                assert!(
                    message.ends_with(" for QoS 2 publish (topic 'p/t')"),
                    "pinned suffix mismatch: {message}"
                );
            }
            other => panic!("PUBACK must not confirm a QoS 2 publish, got {other:?}"),
        }

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn qos0_publish_does_not_wait_even_with_confirm_on() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::WithholdConnack);
        let mut producer = make_producer(broker.addr(), true, 300).await;

        let result =
            tokio::time::timeout(TEST_TIMEOUT, producer.call(exchange_for("p/t", Some("0"))))
                .await
                .expect("QoS 0 publish must not wait for any broker ack");
        assert!(
            result.is_ok(),
            "QoS 0 enqueues without confirmation: {result:?}"
        );

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn legacy_fire_and_forget_returns_without_confirmation() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::WithholdPubAck);
        let mut producer = make_producer(broker.addr(), false, 300).await;

        let result =
            tokio::time::timeout(TEST_TIMEOUT, producer.call(exchange_for("p/t", Some("1"))))
                .await
                .expect("legacy producer path must finish within the test timeout");
        assert!(
            result.is_ok(),
            "confirm_publish=false enqueues only: {result:?}"
        );

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn confirmed_future_first_polled_after_deadline_returns_ready_err() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::WithholdPubAck);
        let mut producer = make_producer(broker.addr(), true, 100).await;

        // Obtain the call future without polling it: the deadline is anchored at
        // `call` entry, so a first poll after it has passed must be a Ready error.
        let mut fut = std::pin::pin!(producer.call(exchange_for("late/t", Some("1"))));
        tokio::time::sleep_until(tokio::time::Instant::now() + Duration::from_millis(150)).await;

        let mut cx = Context::from_waker(Waker::noop());
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(Err(CamelError::ProcessorError(message))) => assert_eq!(
                message,
                "mqtt producer: publish not confirmed within 100ms: no PUBACK/PUBCOMP from broker (topic 'late/t')"
            ),
            Poll::Ready(Err(other)) => panic!("expected ProcessorError, got {other:?}"),
            Poll::Ready(Ok(_)) => panic!("deadline must fail on first poll, not succeed"),
            Poll::Pending => panic!(
                "first poll after the deadline must be Ready; a poll-started clock would be Pending here"
            ),
        }

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn burst_20_confirmed_publishes_all_succeed() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::AckQos1);
        let producer = make_producer(broker.addr(), true, 2000).await;

        let mut tasks = Vec::new();
        for i in 0..20 {
            let mut task_producer = producer.clone();
            let topic = format!("b/{i}");
            tasks.push(tokio::spawn(async move {
                task_producer.call(exchange_for(&topic, Some("1"))).await
            }));
        }

        for task in tasks {
            let outcome = tokio::time::timeout(TEST_TIMEOUT, task)
                .await
                .expect("burst publish task must finish within the test timeout")
                .expect("burst publish task must not panic");
            assert!(
                outcome.is_ok(),
                "confirmed publish must succeed: {outcome:?}"
            );
        }

        let publishes = broker.received_publishes();
        assert_eq!(publishes.len(), 20, "broker observes all 20 publishes");
        let mut pkids = HashSet::new();
        for publish in &publishes {
            let pkid = publish.pkid.expect("QoS 1 publish carries a packet id");
            assert!(pkids.insert(pkid), "duplicate pkid observed: {pkid}");
        }

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn saturated_offline_two_waves_bound_admission() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::WithholdConnack);
        let producer = make_producer(broker.addr(), true, 400).await;

        // Wave 1 fills the 16-slot request channel; its shared deadline expires
        // and every permit is released while the channel still holds the requests.
        let mut wave1 = Vec::new();
        for i in 0..16 {
            let mut task_producer = producer.clone();
            let topic = format!("w/{i}");
            let task =
                tokio::spawn(
                    async move { task_producer.call(exchange_for(&topic, Some("1"))).await },
                );
            wave1.push((i, task));
        }
        for (i, task) in wave1 {
            let outcome = tokio::time::timeout(TEST_TIMEOUT, task)
                .await
                .expect("wave 1 publish must fail within the test timeout")
                .expect("wave 1 task must not panic");
            match outcome {
                Err(CamelError::ProcessorError(message)) => assert_eq!(
                    message,
                    format!(
                        "mqtt producer: publish not confirmed within 400ms: no PUBACK/PUBCOMP from broker (topic 'w/{i}')"
                    )
                ),
                other => panic!("expected wave 1 timeout ProcessorError, got {other:?}"),
            }
        }

        assert_eq!(
            producer.available_permits(),
            16,
            "wave 1 released every permit"
        );
        let probe = producer.probe_channel_full("probe/w");
        assert!(
            matches!(probe, Err(rumqttc::ClientError::RequestChannelFull(_))),
            "wave 1 left the request channel full: {probe:?}"
        );

        // Wave 2 re-acquires the released permits and then blocks on channel
        // admission; the shared deadline still covers admission.
        let mut wave2 = Vec::new();
        for i in 0..16 {
            let mut task_producer = producer.clone();
            let topic = format!("w2/{i}");
            let task =
                tokio::spawn(
                    async move { task_producer.call(exchange_for(&topic, Some("1"))).await },
                );
            wave2.push((i, task));
        }
        wait_until_bounded(
            || producer.available_permits() == 0,
            "wave 2 holds all permits",
        )
        .await;

        // Configured 400ms deadline plus a stated 1600ms scheduling margin.
        let outer = Duration::from_millis(400 + 1600);
        for (i, task) in wave2 {
            let outcome = tokio::time::timeout(outer, task)
                .await
                .expect("wave 2 publish must fail within the configured timeout plus margin")
                .expect("wave 2 task must not panic");
            match outcome {
                Err(CamelError::ProcessorError(message)) => assert_eq!(
                    message,
                    format!(
                        "mqtt producer: publish not confirmed within 400ms: no PUBACK/PUBCOMP from broker (topic 'w2/{i}')"
                    )
                ),
                other => panic!("expected wave 2 timeout ProcessorError, got {other:?}"),
            }
        }

        assert!(
            broker.received_publishes().is_empty(),
            "nothing reached the wire with CONNACK withheld"
        );

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn qos0_staged_saturation_bounds_confirmed_call() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::WithholdConnack);
        let mut producer = make_producer(broker.addr(), true, 500).await;

        // Stage 1: 16 sequential legacy QoS 0 calls fill the request channel and
        // release their permits before any blocker is staged.
        for i in 0..16 {
            let topic = format!("s/fill/{i}");
            let result =
                tokio::time::timeout(TEST_TIMEOUT, producer.call(exchange_for(&topic, Some("0"))))
                    .await
                    .expect("stage 1 QoS 0 call must return within the test timeout");
            assert!(
                result.is_ok(),
                "legacy QoS 0 enqueues without confirmation: {result:?}"
            );
        }
        assert_eq!(
            producer.available_permits(),
            16,
            "stage 1 calls released their permits"
        );

        // Stage 2: 16 further QoS 0 calls block on channel admission holding
        // every in-flight permit.
        let mut blockers = Vec::new();
        for i in 0..16 {
            let mut task_producer = producer.clone();
            let topic = format!("s/block/{i}");
            blockers.push(tokio::spawn(async move {
                task_producer.call(exchange_for(&topic, Some("0"))).await
            }));
        }
        wait_until_bounded(
            || producer.available_permits() == 0,
            "stage 2 QoS 0 callers hold all permits",
        )
        .await;

        // Stage 3: the confirmed call fails on the shared deadline while the
        // fire-and-forget callers stay pending.
        let result = tokio::time::timeout(
            TEST_TIMEOUT,
            producer.call(exchange_for("s/confirmed", Some("1"))),
        )
        .await
        .expect("confirmed call must fail within the test timeout");
        match result {
            Err(CamelError::ProcessorError(message)) => assert_eq!(
                message,
                "mqtt producer: publish not confirmed within 500ms: no PUBACK/PUBCOMP from broker (topic 's/confirmed')"
            ),
            other => panic!("expected confirmed timeout ProcessorError, got {other:?}"),
        }
        for blocker in &blockers {
            assert!(
                !blocker.is_finished(),
                "stage 2 QoS 0 caller must still be pending"
            );
        }

        for blocker in blockers {
            blocker.abort();
        }
        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn broker_drop_fails_pending_publishes_releases_permits() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::DropThenAck { drop_after: 16 });
        let mut producer = make_producer(broker.addr(), true, 3000).await;

        // Stage all 16 confirmed publishes in known order: each is broker-observed
        // before the next is submitted, so the broker drops on the 16th publish.
        let mut tasks = Vec::new();
        for i in 0..16usize {
            let mut task_producer = producer.clone();
            let topic = format!("d/{i}");
            tasks.push(tokio::spawn(async move {
                task_producer.call(exchange_for(&topic, Some("1"))).await
            }));
            let expected = i + 1;
            wait_until_bounded(
                || broker.received_publishes().len() == expected,
                "staged publish observed by broker",
            )
            .await;
        }

        let deadline_error =
            "mqtt producer: publish not confirmed: message dropped due to session reset";
        for task in tasks {
            let outcome = tokio::time::timeout(TEST_TIMEOUT, task)
                .await
                .expect("dropped-session publish must fail within the test timeout")
                .expect("dropped-session task must not panic");
            match outcome {
                Err(CamelError::ProcessorError(message)) => {
                    assert_eq!(message, deadline_error)
                }
                other => panic!("expected SessionReset ProcessorError, got {other:?}"),
            }
        }

        // A further publish succeeds: every permit was released on failure.
        let result = tokio::time::timeout(
            TEST_TIMEOUT,
            producer.call(exchange_for("d/after", Some("1"))),
        )
        .await
        .expect("post-recovery publish must finish within the test timeout");
        assert!(
            result.is_ok(),
            "permit was released for a further publish: {result:?}"
        );

        wait_until_bounded(
            || broker.received_publishes().len() == 17,
            "post-recovery publish observed",
        )
        .await;
        let publishes = broker.received_publishes();
        assert_eq!(publishes.len(), 17, "16 staged publishes plus d/after");

        let expected_order: Vec<String> = (0..16).map(|i| format!("d/{i}")).collect();
        let observed_order: Vec<String> = publishes[..16]
            .iter()
            .map(|publish| publish.topic.clone())
            .collect();
        assert_eq!(
            observed_order, expected_order,
            "first 16 publishes observed in request (FIFO) order"
        );

        let after_drop: Vec<&ReceivedPublish> = publishes[16..].iter().collect();
        assert_eq!(
            after_drop.len(),
            1,
            "nothing is re-sent after the fresh-session reset"
        );
        assert_eq!(
            after_drop[0].topic, "d/after",
            "only d/after reaches the reconnect"
        );

        let mut seen = HashSet::new();
        for publish in &publishes {
            assert!(
                seen.insert(publish.topic.clone()),
                "topic observed more than once: {}",
                publish.topic
            );
        }

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn cancelled_publish_releases_permit_to_progressing_caller() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::WithholdPubAckExcept {
            ack_topics: vec!["witness/unique".to_string()],
        });
        let mut producer = make_producer(broker.addr(), true, 30_000).await;

        // 16 confirmed holders exhaust every permit; their long deadline cannot
        // expire during the test.
        let mut holders = Vec::new();
        for i in 0..16 {
            let mut holder_producer = producer.clone();
            let topic = format!("h/{i}");
            holders.push(tokio::spawn(async move {
                holder_producer.call(exchange_for(&topic, Some("1"))).await
            }));
        }
        wait_until_bounded(
            || broker.received_publishes().len() == 16,
            "all 16 holders admitted and flushed",
        )
        .await;

        // Create the witness without spawning and explicitly poll it to Pending:
        // all 16 permits are held, so it blocks on permit acquisition.
        let mut witness = std::pin::pin!(producer.call(exchange_for("witness/unique", Some("1"))));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(
            matches!(witness.as_mut().poll(&mut cx), Poll::Pending),
            "witness must block on permit acquisition while all 16 permits are held"
        );

        let witness_started = Instant::now();
        // Abort one holder: dropping its confirmed future releases its permit.
        holders[0].abort();

        let outcome = tokio::time::timeout(TEST_TIMEOUT, witness.as_mut())
            .await
            .expect("witness must complete within the test timeout once a permit is released");
        assert!(
            outcome.is_ok(),
            "witness must succeed after acquiring the released permit: {outcome:?}"
        );
        assert!(
            witness_started.elapsed() < Duration::from_secs(2),
            "witness completed well before any 30s holder deadline"
        );
        assert!(
            broker
                .received_publishes()
                .iter()
                .any(|publish| publish.topic == "witness/unique"),
            "broker observed and PUBACKed the uniquely identified publish"
        );
        for holder in holders.iter().skip(1) {
            assert!(
                !holder.is_finished(),
                "non-aborted holder must still be awaiting its withheld PUBACK"
            );
        }

        for holder in holders.iter().skip(1) {
            holder.abort();
        }
        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn last_owner_drop_fails_pending_confirmed_publishes() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::WithholdPubAck);
        let mut producer = make_producer(broker.addr(), true, 30_000).await;

        let mut tasks = Vec::new();
        for i in 0..4 {
            let topic = format!("shutdown/{i}");
            let future = producer.call(exchange_for(&topic, Some("1")));
            tasks.push(tokio::spawn(future));
        }

        wait_until_bounded(
            || broker.received_publishes().len() == 4,
            "four pending publishes observed by broker",
        )
        .await;
        assert_eq!(
            broker.received_publishes().len(),
            4,
            "broker observed all four pending publishes before owner drop"
        );

        // Drop the only driver owner; the four call futures remain live and
        // must fail with the event-loop-dropped notice error well before the
        // 30s confirmation deadlines.
        drop(producer);

        for task in tasks {
            let outcome = tokio::time::timeout(TEST_TIMEOUT, task)
                .await
                .expect("pending publish must fail within the test timeout")
                .expect("pending publish task must not panic");
            match outcome {
                Err(CamelError::ProcessorError(message)) => assert_eq!(
                    message,
                    "mqtt producer: publish not confirmed: event loop dropped notice sender"
                ),
                other => panic!("expected event-loop-dropped ProcessorError, got {other:?}"),
            }
        }

        assert_eq!(
            broker.received_publishes().len(),
            4,
            "dropping the last owner does not publish more messages"
        );
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn repeated_bursts_restore_admission() {
        let broker = ProducerBroker::bind().await;
        let gate = AckGate::new();
        let handle = broker.serve(ProducerScript::AckQos1Gated { gate: gate.clone() });
        let mut producer = make_producer(broker.addr(), true, 30_000).await;

        let mut cumulative_topics = HashSet::new();
        for wave in 0..3usize {
            let base_publishes = broker.received_publishes().len();
            let mut tasks = Vec::new();
            for i in 0..20 {
                let topic = format!("wave{wave}/t{i}");
                cumulative_topics.insert(topic.clone());
                let mut task_producer = producer.clone();
                tasks.push(tokio::spawn(async move {
                    task_producer.call(exchange_for(&topic, Some("1"))).await
                }));
            }

            wait_until_bounded(
                || broker.received_publishes().len() == base_publishes + 16,
                "wave admitted exactly 16 publishes with gate closed",
            )
            .await;
            assert_eq!(
                broker.received_publishes().len(),
                base_publishes + 16,
                "closed gate admits exactly 16 publishes"
            );
            assert_eq!(
                producer.available_permits(),
                0,
                "all 16 permits held while acknowledgements are gated"
            );
            for (i, task) in tasks.iter().enumerate() {
                assert!(
                    !task.is_finished(),
                    "no wave task finishes while its PUBACK is gated (task {i})"
                );
            }

            gate.allow(16);
            wait_until_bounded(
                || broker.received_publishes().len() == base_publishes + 20,
                "wave admitted all 20 publishes after releasing 16 acknowledgements",
            )
            .await;
            assert_eq!(
                broker.received_publishes().len(),
                base_publishes + 20,
                "remaining four publishes reach the broker after 16 permits"
            );

            gate.allow(4);
            for task in tasks {
                let outcome = tokio::time::timeout(TEST_TIMEOUT, task)
                    .await
                    .expect("wave task must finish within the test timeout")
                    .expect("wave task must not panic");
                assert!(
                    outcome.is_ok(),
                    "confirmed publish must succeed: {outcome:?}"
                );
            }
            assert_eq!(
                producer.available_permits(),
                16,
                "wave restored all 16 admission permits"
            );

            let publishes = broker.received_publishes();
            assert_eq!(
                publishes.len(),
                (wave + 1) * 20,
                "broker observed every wave publish"
            );
            let distinct: HashSet<String> =
                publishes.into_iter().map(|publish| publish.topic).collect();
            assert_eq!(
                distinct, cumulative_topics,
                "broker observed the exact cumulative distinct topics after wave {wave}"
            );
            assert_eq!(
                distinct.len(),
                (wave + 1) * 20,
                "cumulative distinct topic count is 20, 40, then 60"
            );
        }

        gate.allow(1);
        let witness = tokio::time::timeout(
            TEST_TIMEOUT,
            producer.call(exchange_for("witness/final", Some("1"))),
        )
        .await
        .expect("witness publish must finish within the test timeout");
        assert!(
            witness.is_ok(),
            "final witness publish must succeed: {witness:?}"
        );

        wait_until_bounded(
            || broker.received_publishes().len() == 61,
            "witness publish observed by broker",
        )
        .await;
        let publishes = broker.received_publishes();
        assert_eq!(publishes.len(), 61, "60 wave publishes plus one witness");
        assert_eq!(
            publishes.last().expect("61 publishes recorded").topic,
            "witness/final",
            "witness is publish 61"
        );

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn producer_records_publish_success_fire_and_forget() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::WithholdPubAck);
        let rt = RecordingRuntimeObservability::new(true);
        let mut producer = make_producer_with_rt(broker.addr(), false, 300, rt.clone()).await;

        let result =
            tokio::time::timeout(TEST_TIMEOUT, producer.call(exchange_for("p/t", Some("1"))))
                .await
                .expect("fire-and-forget publish must finish within the test timeout");
        assert!(result.is_ok(), "publish must succeed: {result:?}");
        assert_eq!(
            rt.ops(),
            vec![(
                "mqtt".to_string(),
                "publish".to_string(),
                "success".to_string()
            )]
        );
        assert!(
            rt.errors().is_empty(),
            "errors must stay empty: {:?}",
            rt.errors()
        );

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn producer_records_publish_success_confirmed() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::AckQos1);
        let rt = RecordingRuntimeObservability::new(true);
        let mut producer = make_producer_with_rt(broker.addr(), true, 2000, rt.clone()).await;

        let result =
            tokio::time::timeout(TEST_TIMEOUT, producer.call(exchange_for("p/t", Some("1"))))
                .await
                .expect("confirmed publish must finish within the test timeout");
        assert!(result.is_ok(), "publish must succeed: {result:?}");
        assert_eq!(
            rt.ops(),
            vec![(
                "mqtt".to_string(),
                "publish".to_string(),
                "success".to_string()
            )]
        );
        assert!(
            rt.errors().is_empty(),
            "errors must stay empty: {:?}",
            rt.errors()
        );

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn producer_records_publish_failure_on_validation_error() {
        let broker = ProducerBroker::bind().await;
        let rt = RecordingRuntimeObservability::new(true);
        let mut producer = make_producer_with_rt(broker.addr(), true, 1000, rt.clone()).await;

        let result = producer.call(exchange_for("p/t", Some("9"))).await;
        assert!(
            matches!(result, Err(CamelError::Config(_))),
            "invalid CamelMqttQos must fail as Config: {result:?}"
        );
        assert_eq!(
            rt.ops(),
            vec![(
                "mqtt".to_string(),
                "publish".to_string(),
                "failure".to_string()
            )]
        );
        assert_eq!(
            rt.errors(),
            vec![("mqtt".to_string(), "e:mqtt:publish".to_string())]
        );

        drop(producer);
    }

    #[tokio::test]
    async fn producer_records_publish_failure_on_confirmation_timeout() {
        let broker = ProducerBroker::bind().await;
        let handle = broker.serve(ProducerScript::WithholdPubAck);
        let rt = RecordingRuntimeObservability::new(true);
        let mut producer = make_producer_with_rt(broker.addr(), true, 300, rt.clone()).await;

        let outer = Duration::from_millis(800);
        let result = tokio::time::timeout(outer, producer.call(exchange_for("p/t", Some("1"))))
            .await
            .expect("unconfirmed publish must fail within the outer timeout");
        assert!(
            matches!(result, Err(CamelError::ProcessorError(_))),
            "confirmation timeout must fail as ProcessorError: {result:?}"
        );
        assert_eq!(
            rt.ops(),
            vec![(
                "mqtt".to_string(),
                "publish".to_string(),
                "failure".to_string()
            )]
        );
        assert_eq!(
            rt.errors(),
            vec![("mqtt".to_string(), "e:mqtt:publish".to_string())]
        );

        drop(producer);
        abort_broker(handle).await;
    }

    #[tokio::test]
    async fn producer_switch_off_suppresses_ops_but_keeps_error() {
        let broker = ProducerBroker::bind().await;
        let rt = RecordingRuntimeObservability::new(false);
        let mut producer = make_producer_with_rt(broker.addr(), true, 1000, rt.clone()).await;

        let result = producer.call(exchange_for("p/t", Some("9"))).await;
        assert!(
            matches!(result, Err(CamelError::Config(_))),
            "invalid CamelMqttQos must fail as Config: {result:?}"
        );
        assert!(
            rt.ops().is_empty(),
            "ops must be suppressed: {:?}",
            rt.ops()
        );
        assert_eq!(
            rt.errors(),
            vec![("mqtt".to_string(), "e:mqtt:publish".to_string())]
        );

        drop(producer);
    }
}
