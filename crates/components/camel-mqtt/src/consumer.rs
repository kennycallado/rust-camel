// MQTT Consumer: subscribes to topics and feeds Exchanges into the route pipeline.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use camel_api::CamelError;
use camel_component_api::{
    ConcurrencyModel, Consumer, ConsumerContext, ConsumerStartupMode, NetworkRetryPolicy,
    RuntimeObservability,
};
use rumqttc::{AsyncClient, Event, MqttOptions, NetworkOptions, Packet, QoS};

use crate::client_id::build_client_id_with_override;
use crate::config::{AckMode, MqttBrokerConfig, MqttEndpointConfig, check_payload_len};
use crate::headers::build_exchange;

/// Decide whether to (re)subscribe after a ConnAck.
///
/// With `clean_session=false` and a persisted session, the broker reports
/// `session_present=true` and subscriptions are already active — resubscribing
/// would duplicate them. With `session_present=false`, subscribe.
fn should_resubscribe(session_present: bool) -> bool {
    !session_present
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AckDecision {
    /// Do not send a manual ack (QoS 0, or auto-ack mode).
    NoAck,
    /// Ack only after the downstream pipeline succeeds.
    AckAfterSuccess,
}

/// Decide ack handling from the *received* packet QoS (not the configured QoS).
///
/// A QoS 0 message is never acked regardless of mode; under manual mode a QoS 1/2
/// message is acked only after the downstream pipeline succeeds. Using the received
/// QoS matters because a subscription at QoS 1 can still deliver QoS 0 messages.
fn ack_decision(ack_mode: &AckMode, received_qos: QoS) -> AckDecision {
    match (ack_mode, received_qos) {
        (AckMode::Manual, QoS::AtLeastOnce) | (AckMode::Manual, QoS::ExactlyOnce) => {
            AckDecision::AckAfterSuccess
        }
        _ => AckDecision::NoAck,
    }
}

pub struct MqttConsumer {
    config: MqttEndpointConfig,
    broker: MqttBrokerConfig,
    client_id_prefix: String,
    fallback_reconnect: NetworkRetryPolicy,
    runtime: Arc<dyn RuntimeObservability>,
    cancel_token: Option<CancellationToken>,
    task_handle: Option<JoinHandle<Result<(), CamelError>>>,
    route_id: Option<String>,
}

impl MqttConsumer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: MqttEndpointConfig,
        runtime: Arc<dyn RuntimeObservability>,
        broker: MqttBrokerConfig,
        client_id_prefix: String,
        fallback_reconnect: NetworkRetryPolicy,
    ) -> Self {
        Self {
            config,
            broker,
            client_id_prefix,
            fallback_reconnect,
            runtime,
            cancel_token: None,
            task_handle: None,
            route_id: None,
        }
    }
}

pub fn validate_for_consumer(config: &MqttEndpointConfig) -> Result<(), CamelError> {
    if config.subscriptions.is_empty() {
        return Err(CamelError::Config(
            "mqtt consumer: no subscriptions defined (set path topic or ?topics=)".into(),
        ));
    }
    config.validate()
}

#[async_trait]
impl Consumer for MqttConsumer {
    async fn start(&mut self, ctx: ConsumerContext) -> Result<(), CamelError> {
        if self.cancel_token.is_some() {
            return Err(CamelError::EndpointCreationFailed(
                "MQTT consumer already started".into(),
            ));
        }

        let route_id = ctx.route_id().to_string();
        self.route_id = Some(route_id.clone());

        let client_id = build_client_id_with_override(
            &self.client_id_prefix,
            &route_id,
            &format!(
                "{}-{}",
                self.config.broker_name,
                self.config.subscriptions.join(",")
            ),
            self.config.client_id_override.as_deref(),
        );

        let cancel_token = ctx.cancel_token();
        self.cancel_token = Some(cancel_token.clone());

        let reconnect = self.config.effective_reconnect(&self.fallback_reconnect);

        let config = self.config.clone();
        let broker = self.broker.clone();
        let runtime = self.runtime.clone();

        // rumqttc v0.33 has no synchronous connect path: the TCP/ConnAck exchange
        // is driven entirely by EventLoop::poll() inside the spawned task, so we
        // cannot await a "broker connected" signal here without duplicating the
        // entire eventloop state machine. We mark ready before the spawn —
        // readiness here means "consumer task is being started and will
        // (re)connect asynchronously", not "broker handshake has completed".
        // The 10s connect_timeout inside run_consumer_loop bounds how long
        // the first handshake can take.
        ctx.mark_ready();

        let handle = tokio::spawn(run_consumer_loop(
            config,
            broker,
            client_id,
            reconnect,
            ctx,
            cancel_token,
            runtime,
            route_id,
        ));
        self.task_handle = Some(handle);
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        if let Some(token) = &self.cancel_token {
            token.cancel();
        }
        let route_id = self.route_id.as_deref().unwrap_or("?");
        let mut result = Ok(());
        if let Some(mut handle) = self.task_handle.take() {
            match tokio::time::timeout(Duration::from_secs(10), &mut handle).await {
                Ok(Ok(Ok(()))) => {}
                Ok(Ok(Err(e))) => {
                    self.runtime
                        .metrics()
                        .increment_errors(route_id, "b-prime:mqtt:stop-task-error");
                    // log-policy: outside-contract
                    error!(route_id = %route_id, "MQTT consumer task error on stop: {e}");
                    result = Err(e);
                }
                Ok(Err(join_err)) => {
                    // log-policy: system-broken
                    error!(route_id = %route_id, "MQTT consumer task panicked: {join_err}");
                    result = Err(CamelError::ProcessorError(format!(
                        "task panicked: {join_err}"
                    )));
                }
                Err(_) => {
                    handle.abort();
                    let _ = handle.await;
                    warn!("MQTT consumer did not stop in 10s; aborted");
                }
            }
        }
        self.cancel_token = None;
        result
    }

    fn concurrency_model(&self) -> ConcurrencyModel {
        ConcurrencyModel::Sequential
    }

    fn startup_mode(&self) -> ConsumerStartupMode {
        // MQTT is a networked, broker-binding consumer: an unreachable broker
        // would otherwise leave the route marked "started" while the spawned
        // task silently retries forever. Declaring Explicit lets the runtime
        // await mark_ready() (see start() note for the rumqttc limitation).
        ConsumerStartupMode::Explicit
    }

    fn background_task_handle(&mut self) -> Option<JoinHandle<Result<(), CamelError>>> {
        self.task_handle.take()
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_consumer_loop(
    config: MqttEndpointConfig,
    broker: MqttBrokerConfig,
    client_id: String,
    reconnect: NetworkRetryPolicy,
    ctx: ConsumerContext,
    cancel_token: CancellationToken,
    runtime: Arc<dyn RuntimeObservability>,
    route_id: String,
) -> Result<(), CamelError> {
    let (host, port) = broker.host_port()?;
    let mut mqtt_opts = MqttOptions::new(&client_id, (host, port));
    mqtt_opts.set_keep_alive(config.keep_alive_secs as u16);
    mqtt_opts.set_clean_session(config.clean_session);
    // The ack mode MUST be set before the client builder consumes MqttOptions.
    mqtt_opts.set_ack_mode(match config.ack_mode {
        AckMode::Manual => rumqttc::AckMode::Manual,
        AckMode::Auto => rumqttc::AckMode::Automatic,
    });

    if let (Some(user), Some(pass)) = (&broker.username, &broker.password) {
        mqtt_opts.set_credentials(user, pass.as_bytes().to_vec());
    }

    // TLS setup (feature-gated)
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

    // Unbounded client queues: in manual-ack mode `client.ack().await` enqueues into
    // `control_requests`, and `EventLoop::select()` returns buffered publishes before
    // draining requests. With the former capacity-10 bound, the sole polling task
    // parks once ≥10 acks queue — deadlock at 11 messages (bd rc-fas4x). Memory stays
    // bounded by read batching, control-drain cadence, and subscription count.
    let (client, mut eventloop) = AsyncClient::builder(mqtt_opts).unbounded().build();

    let mut net_opts = NetworkOptions::new();
    net_opts.set_connection_timeout(10);
    eventloop.set_network_options(net_opts);

    let qos = config.qos.to_rumqttc();
    let mut attempt: u32 = 0;

    loop {
        tokio::select! {
            biased;
            _ = cancel_token.cancelled() => {
                info!(route_id = %route_id, "MQTT consumer shutting down");
                break;
            }
            event = eventloop.poll() => {
                match event {
                    Ok(Event::Incoming(Packet::ConnAck(ack))) => {
                        attempt = 0;
                        if should_resubscribe(ack.session_present) {
                            for filter in &config.subscriptions {
                                if let Err(e) = client.subscribe(filter, qos).await {
                                    runtime.metrics().increment_errors(&route_id, "b-prime:mqtt:subscribe-failed");
                                    // log-policy: outside-contract
                                    error!(route_id = %route_id, filter = %filter, error = %e, "Failed to subscribe");
                                    return Err(CamelError::ProcessorError(e.to_string()));
                                }
                            }
                        }
                    }
                    Ok(Event::Incoming(Packet::Publish(publish))) => {
                        check_payload_len(publish.payload.len(), config.max_payload_bytes)?;

                        let exchange = build_exchange(&publish, &client_id);
                        match ack_decision(&config.ack_mode, publish.qos) {
                            AckDecision::NoAck => {
                                ctx.send(exchange).await?;
                            }
                            AckDecision::AckAfterSuccess => {
                                match ctx.send_and_wait(exchange).await {
                                    Ok(_) => {
                                        if let Err(e) = client.ack(&publish).await {
                                            runtime.metrics().increment_errors(&route_id, "b-prime:mqtt:ack-failed");
                                            // log-policy: outside-contract
                                            error!(route_id = %route_id, error = %e, "Failed to send MQTT ack");
                                            return Err(CamelError::ProcessorError(e.to_string()));
                                        }
                                    }
                                    Err(e) => {
                                        runtime.metrics().increment_errors(&route_id, "b-prime:mqtt:pipeline-failed");
                                        // log-policy: outside-contract
                                        error!(route_id = %route_id, error = %e, "Pipeline failed; closing MQTT connection for redelivery");
                                        return Err(e);
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        warn!(route_id = %route_id, error = %e, "MQTT connection error; will retry");
                        let delay = reconnect.delay_for(attempt);
                        attempt = attempt.saturating_add(1);
                        tokio::select! {
                            biased;
                            _ = cancel_token.cancelled() => break,
                            _ = tokio::time::sleep(delay) => {}
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::mpsc;
    use tokio::time::timeout;

    use camel_component_api::{ExchangeEnvelope, NoopRuntimeObservability};

    use crate::config::{AckMode, MqttBrokerConfig, MqttEndpointConfig, QosLevel};
    use crate::test_broker::{AfterSubAck, FakeMqttBroker};
    use rumqttc::QoS;

    #[test]
    fn consumer_validate_rejects_empty_subscriptions() {
        let config = MqttEndpointConfig::default();
        let result = validate_for_consumer(&config);
        assert!(result.is_err());
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn consumer_validate_accepts_valid_config() {
        let mut config = MqttEndpointConfig::default();
        config.broker_name = "local".to_string();
        config.subscriptions = vec!["sensors/#".to_string()];
        let result = validate_for_consumer(&config);
        assert!(result.is_ok());
    }

    #[test]
    fn concurrency_model_is_sequential() {
        let config = MqttEndpointConfig::default();
        let rt = std::sync::Arc::new(camel_component_api::NoopRuntimeObservability);
        let consumer = MqttConsumer::new(
            config,
            rt,
            crate::config::MqttBrokerConfig {
                url: "mqtt://localhost:1883".to_string(),
                username: None,
                password: None,
                tls_ca_cert: None,
            },
            "camel".to_string(),
            NetworkRetryPolicy::default(),
        );
        assert!(matches!(
            consumer.concurrency_model(),
            camel_component_api::ConcurrencyModel::Sequential
        ));
    }

    #[test]
    fn resubscribe_decision_respects_session_present() {
        assert!(should_resubscribe(false));
        assert!(!should_resubscribe(true));
    }

    #[test]
    fn ack_decision_matches_qos_and_mode() {
        assert_eq!(
            ack_decision(&AckMode::Manual, QoS::AtMostOnce),
            AckDecision::NoAck
        );
        assert_eq!(
            ack_decision(&AckMode::Manual, QoS::AtLeastOnce),
            AckDecision::AckAfterSuccess
        );
        assert_eq!(
            ack_decision(&AckMode::Manual, QoS::ExactlyOnce),
            AckDecision::AckAfterSuccess
        );
        assert_eq!(
            ack_decision(&AckMode::Auto, QoS::AtLeastOnce),
            AckDecision::NoAck
        );
    }

    #[test]
    fn payload_limit_rejects_oversized() {
        assert!(check_payload_len(100, 50).is_err());
        assert!(check_payload_len(50, 50).is_ok());
        assert!(check_payload_len(0, 50).is_ok());
    }

    // ── Manual ack drain regression harness ──────────────────────────────

    const TASK_TIMEOUT: Duration = Duration::from_secs(60);
    const JOIN_TIMEOUT: Duration = Duration::from_secs(5);
    const DELIVERY_TIMEOUT: Duration = Duration::from_secs(10);

    type LoopResult = Result<(), CamelError>;
    type BrokerResult = Result<(), String>;
    type DrainOutcome = Result<(LoopResult, BrokerResult), String>;

    fn manual_qos1_config(ack_mode: AckMode) -> MqttEndpointConfig {
        MqttEndpointConfig {
            subscriptions: vec!["drain/test".to_string()],
            qos: QosLevel::AtLeastOnce,
            ack_mode,
            clean_session: false,
            keep_alive_secs: 60,
            max_payload_bytes: 256 * 1024,
            ..MqttEndpointConfig::default()
        }
    }

    fn broker_config(addr: SocketAddr) -> MqttBrokerConfig {
        MqttBrokerConfig {
            url: format!("mqtt://{addr}"),
            username: None,
            password: None,
            tls_ca_cert: None,
        }
    }

    #[derive(Clone, Copy)]
    enum Pipeline {
        SucceedAll,
        FailAt(u16, &'static str),
    }

    fn spawn_pipeline(
        mut rx: mpsc::Receiver<ExchangeEnvelope>,
        counter: Arc<AtomicUsize>,
        mode: Pipeline,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut ordinal: u16 = 0;
            loop {
                let envelope = match timeout(TASK_TIMEOUT, rx.recv()).await {
                    Ok(Some(envelope)) => envelope,
                    Ok(None) => break,
                    Err(_) => break,
                };
                ordinal = ordinal.saturating_add(1);
                let ExchangeEnvelope {
                    exchange, reply_tx, ..
                } = envelope;
                let fail_marker = match mode {
                    Pipeline::SucceedAll => None,
                    Pipeline::FailAt(target, marker) if target == ordinal => Some(marker),
                    Pipeline::FailAt(..) => None,
                };
                match reply_tx {
                    Some(reply) => {
                        let payload = match fail_marker {
                            Some(marker) => Err(CamelError::ProcessorError(marker.to_string())),
                            None => Ok(exchange),
                        };
                        if reply.send(payload).is_ok() {
                            counter.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    None => {
                        counter.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        })
    }

    async fn drive_loop(
        config: MqttEndpointConfig,
        broker: MqttBrokerConfig,
        cancel: CancellationToken,
        mode: Pipeline,
    ) -> (
        JoinHandle<Result<(), CamelError>>,
        JoinHandle<()>,
        Arc<AtomicUsize>,
    ) {
        let (tx, rx) = mpsc::channel(64);
        let counter = Arc::new(AtomicUsize::new(0));
        let ctx = ConsumerContext::new(tx, cancel.clone(), "route".to_string());
        let pipeline_handle = spawn_pipeline(rx, Arc::clone(&counter), mode);
        let loop_handle = tokio::spawn(run_consumer_loop(
            config,
            broker,
            "test-client".to_string(),
            NetworkRetryPolicy::default(),
            ctx,
            cancel,
            Arc::new(NoopRuntimeObservability),
            "route".to_string(),
        ));
        (loop_handle, pipeline_handle, counter)
    }

    async fn poll_until_bounded(duration: Duration, mut condition: impl FnMut() -> bool) -> bool {
        let wait = async move {
            loop {
                if condition() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        };
        timeout(duration, wait).await.is_ok()
    }

    async fn join_loop_bounded(
        slot: &mut Option<JoinHandle<Result<(), CamelError>>>,
        duration: Duration,
    ) -> Result<Result<(), CamelError>, String> {
        let Some(handle) = slot.as_mut() else {
            return Err("loop handle already joined".to_string());
        };
        match timeout(duration, &mut *handle).await {
            Ok(Ok(result)) => {
                *slot = None;
                Ok(result)
            }
            Ok(Err(join_err)) => {
                *slot = None;
                Err(format!("loop task join failed: {join_err}"))
            }
            Err(_) => Err("loop join timed out".to_string()),
        }
    }

    async fn join_pipeline_bounded(
        slot: &mut Option<JoinHandle<()>>,
        duration: Duration,
    ) -> Result<(), String> {
        let Some(handle) = slot.as_mut() else {
            return Err("pipeline handle already joined".to_string());
        };
        match timeout(duration, &mut *handle).await {
            Ok(Ok(())) => {
                *slot = None;
                Ok(())
            }
            Ok(Err(join_err)) => {
                *slot = None;
                Err(format!("pipeline task join failed: {join_err}"))
            }
            Err(_) => Err("pipeline join timed out".to_string()),
        }
    }

    async fn join_broker_bounded(
        slot: &mut Option<JoinHandle<Result<(), String>>>,
        duration: Duration,
    ) -> Result<Result<(), String>, String> {
        let Some(handle) = slot.as_mut() else {
            return Err("broker handle already joined".to_string());
        };
        match timeout(duration, &mut *handle).await {
            Ok(Ok(result)) => {
                *slot = None;
                Ok(result)
            }
            Ok(Err(join_err)) => {
                *slot = None;
                Err(format!("broker task join failed: {join_err}"))
            }
            Err(_) => Err("broker join timed out".to_string()),
        }
    }

    async fn cleanup_all(
        loop_handle: &mut Option<JoinHandle<Result<(), CamelError>>>,
        pipeline_handle: &mut Option<JoinHandle<()>>,
        broker_handle: &mut Option<JoinHandle<Result<(), String>>>,
    ) {
        if let Some(handle) = loop_handle.as_mut() {
            handle.abort();
            if timeout(JOIN_TIMEOUT, &mut *handle).await.is_ok() {
                *loop_handle = None;
            }
        }
        if let Some(handle) = pipeline_handle.as_mut() {
            handle.abort();
            if timeout(JOIN_TIMEOUT, &mut *handle).await.is_ok() {
                *pipeline_handle = None;
            }
        }
        if let Some(handle) = broker_handle.as_mut() {
            handle.abort();
            if timeout(JOIN_TIMEOUT, &mut *handle).await.is_ok() {
                *broker_handle = None;
            }
        }
    }

    #[tokio::test]
    async fn manual_ack_drains_more_than_ten_inflight() {
        let broker = FakeMqttBroker::bind().await;
        let mut broker_handle = Some(broker.serve_handshake_then(AfterSubAck::Burst(25)));
        let cancel = CancellationToken::new();
        let (loop_handle, pipeline_handle, counter) = drive_loop(
            manual_qos1_config(AckMode::Manual),
            broker_config(broker.addr()),
            cancel.clone(),
            Pipeline::SucceedAll,
        )
        .await;
        let mut loop_handle = Some(loop_handle);
        let mut pipeline_handle = Some(pipeline_handle);

        let expected_acks: Vec<u16> = (1..=25).collect();
        let outcome: DrainOutcome = async {
            // (a) 25 pipeline deliveries
            if !poll_until_bounded(DELIVERY_TIMEOUT, || counter.load(Ordering::SeqCst) == 25).await
            {
                return Err("stage (a): wait for 25 pipeline deliveries".to_string());
            }
            // (b) 25 wire PUBACKs in order
            if !poll_until_bounded(JOIN_TIMEOUT, || broker.pubacks() == expected_acks).await {
                return Err("stage (b): wait for 25 wire PUBACKs".to_string());
            }
            // (c) cancel
            cancel.cancel();
            // (d) loop returns Ok(())
            let loop_result = join_loop_bounded(&mut loop_handle, JOIN_TIMEOUT)
                .await
                .map_err(|reason| format!("stage (d): {reason}"))?;
            // (e) broker observes clean EOF
            if !poll_until_bounded(JOIN_TIMEOUT, || broker.closed()).await {
                return Err("stage (e): wait for broker clean EOF".to_string());
            }
            // (f) broker script join
            let broker_result = join_broker_bounded(&mut broker_handle, JOIN_TIMEOUT)
                .await
                .map_err(|reason| format!("stage (f): {reason}"))?;
            // (g) pipeline join
            join_pipeline_bounded(&mut pipeline_handle, JOIN_TIMEOUT)
                .await
                .map_err(|reason| format!("stage (g): {reason}"))?;
            Ok((loop_result, broker_result))
        }
        .await;

        if let Err(reason) = &outcome {
            eprintln!(
                "manual_ack_drains_more_than_ten_inflight diagnostics: \
                 stage_reached={reason}, dispatched={}, wire_pubacks={:?}, \
                 broker_closed={}, fixture_health={:?}",
                counter.load(Ordering::SeqCst),
                broker.pubacks(),
                broker.closed(),
                broker.health(),
            );
            cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
        }
        assert!(
            outcome.is_ok(),
            "manual_ack_drains_more_than_ten_inflight failed: {}",
            outcome
                .as_ref()
                .err()
                .map(String::as_str)
                .unwrap_or("unknown failure")
        );
        let (loop_result, broker_result) = outcome.expect("asserted Ok above");
        assert!(
            matches!(loop_result, Ok(())),
            "consumer loop must return Ok(()) after cancel, got {loop_result:?}"
        );
        assert_eq!(broker_result, Ok(()), "broker script must end cleanly");
        assert_eq!(
            broker.health(),
            Some(Ok(())),
            "fixture health must be clean"
        );
        assert_eq!(
            broker.pubacks(),
            expected_acks,
            "final wire PUBACK trace must be exactly 1..=25 in order"
        );
        assert!(broker.closed(), "broker must observe clean EOF");
    }

    #[tokio::test]
    async fn pipeline_failure_closes_without_wire_ack() {
        let broker = FakeMqttBroker::bind().await;
        let mut broker_handle = Some(broker.serve_handshake_then(AfterSubAck::OneByOneAfterAcks {
            first_two: [1, 2],
            then: 3,
        }));
        let cancel = CancellationToken::new();
        let (loop_handle, pipeline_handle, counter) = drive_loop(
            manual_qos1_config(AckMode::Manual),
            broker_config(broker.addr()),
            cancel.clone(),
            Pipeline::FailAt(3, "inject-fail-3"),
        )
        .await;
        let mut loop_handle = Some(loop_handle);
        let mut pipeline_handle = Some(pipeline_handle);

        let outcome: DrainOutcome = async {
            let loop_result = join_loop_bounded(&mut loop_handle, DELIVERY_TIMEOUT)
                .await
                .map_err(|reason| format!("stage wait-for-loop-return: {reason}"))?;
            if !matches!(
                &loop_result,
                Err(CamelError::ProcessorError(message)) if message == "inject-fail-3"
            ) {
                return Err(format!(
                    "stage validate-loop-error: unexpected result {loop_result:?}"
                ));
            }
            if !poll_until_bounded(JOIN_TIMEOUT, || broker.closed()).await {
                return Err("stage wait-for-broker-eof: broker closed".to_string());
            }
            let broker_result = join_broker_bounded(&mut broker_handle, JOIN_TIMEOUT)
                .await
                .map_err(|reason| format!("stage join-broker: {reason}"))?;
            join_pipeline_bounded(&mut pipeline_handle, JOIN_TIMEOUT)
                .await
                .map_err(|reason| format!("stage join-pipeline: {reason}"))?;
            Ok((loop_result, broker_result))
        }
        .await;

        if let Err(reason) = &outcome {
            eprintln!(
                "pipeline_failure_closes_without_wire_ack diagnostics: \
                 stage_reached={reason}, dispatched={}, wire_pubacks={:?}, \
                 broker_closed={}, fixture_health={:?}",
                counter.load(Ordering::SeqCst),
                broker.pubacks(),
                broker.closed(),
                broker.health(),
            );
            cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
        }
        assert!(
            outcome.is_ok(),
            "pipeline_failure_closes_without_wire_ack failed: {}",
            outcome
                .as_ref()
                .err()
                .map(String::as_str)
                .unwrap_or("unknown failure")
        );
        let (loop_result, broker_result) = outcome.expect("asserted Ok above");
        assert!(
            matches!(
                &loop_result,
                Err(CamelError::ProcessorError(message)) if message == "inject-fail-3"
            ),
            "loop must return the injected pipeline error, got {loop_result:?}"
        );
        assert_eq!(broker_result, Ok(()), "broker script must end cleanly");
        assert_eq!(
            broker.health(),
            Some(Ok(())),
            "fixture health must be clean"
        );
        assert_eq!(
            broker.pubacks(),
            vec![1, 2],
            "wire PUBACK trace must contain only 1 and 2 (no ack for failed 3)"
        );
        assert!(broker.closed(), "broker must observe clean EOF");
    }

    #[tokio::test]
    async fn auto_ack_mode_drains_and_state_machine_acks() {
        let broker = FakeMqttBroker::bind().await;
        let mut broker_handle = Some(broker.serve_handshake_then(AfterSubAck::Burst(25)));
        let cancel = CancellationToken::new();
        let (loop_handle, pipeline_handle, counter) = drive_loop(
            manual_qos1_config(AckMode::Auto),
            broker_config(broker.addr()),
            cancel.clone(),
            Pipeline::SucceedAll,
        )
        .await;
        let mut loop_handle = Some(loop_handle);
        let mut pipeline_handle = Some(pipeline_handle);

        let expected_acks: Vec<u16> = (1..=25).collect();
        let outcome: DrainOutcome = async {
            if !poll_until_bounded(DELIVERY_TIMEOUT, || counter.load(Ordering::SeqCst) == 25).await
            {
                return Err("stage (a): wait for 25 pipeline deliveries".to_string());
            }
            if !poll_until_bounded(JOIN_TIMEOUT, || broker.pubacks() == expected_acks).await {
                return Err("stage (b): wait for 25 wire PUBACKs".to_string());
            }
            cancel.cancel();
            let loop_result = join_loop_bounded(&mut loop_handle, JOIN_TIMEOUT)
                .await
                .map_err(|reason| format!("stage (d): {reason}"))?;
            if !poll_until_bounded(JOIN_TIMEOUT, || broker.closed()).await {
                return Err("stage (e): wait for broker clean EOF".to_string());
            }
            let broker_result = join_broker_bounded(&mut broker_handle, JOIN_TIMEOUT)
                .await
                .map_err(|reason| format!("stage (f): {reason}"))?;
            join_pipeline_bounded(&mut pipeline_handle, JOIN_TIMEOUT)
                .await
                .map_err(|reason| format!("stage (g): {reason}"))?;
            Ok((loop_result, broker_result))
        }
        .await;

        if let Err(reason) = &outcome {
            eprintln!(
                "auto_ack_mode_drains_and_state_machine_acks diagnostics: \
                 stage_reached={reason}, dispatched={}, wire_pubacks={:?}, \
                 broker_closed={}, fixture_health={:?}",
                counter.load(Ordering::SeqCst),
                broker.pubacks(),
                broker.closed(),
                broker.health(),
            );
            cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
        }
        assert!(
            outcome.is_ok(),
            "auto_ack_mode_drains_and_state_machine_acks failed: {}",
            outcome
                .as_ref()
                .err()
                .map(String::as_str)
                .unwrap_or("unknown failure")
        );
        let (loop_result, broker_result) = outcome.expect("asserted Ok above");
        assert!(
            matches!(loop_result, Ok(())),
            "consumer loop must return Ok(()) after cancel, got {loop_result:?}"
        );
        assert_eq!(broker_result, Ok(()), "broker script must end cleanly");
        assert_eq!(
            broker.health(),
            Some(Ok(())),
            "fixture health must be clean"
        );
        assert_eq!(
            broker.pubacks(),
            expected_acks,
            "final wire PUBACK trace must be exactly 1..=25 in order"
        );
        assert!(broker.closed(), "broker must observe clean EOF");
    }
}
