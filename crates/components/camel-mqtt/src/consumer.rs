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

/// Record exactly one consumer consume observation on `runtime`: the
/// lever-gated `mqtt:consume` operation (success/failure) and, on failure,
/// the never-gated error family entry.
pub(crate) fn record_consume(runtime: &dyn RuntimeObservability, failed: bool) {
    runtime.component_metrics("mqtt").observe("consume", failed);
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
        // is driven entirely by EventLoop::poll() inside the spawned task, so
        // start() only spawns the task. Readiness is signalled by
        // run_consumer_loop on the first successful CONNACK + SUBSCRIBE enqueue
        // (not SUBACK); pre-ready startup errors are propagated with
        // mark_failed. The 10s connect_timeout inside run_consumer_loop bounds
        // how long the first handshake can take.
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
        // await the startup signal resolved by run_consumer_loop on CONNACK +
        // SUBSCRIBE enqueue (or marked failed on pre-ready errors).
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
    let (host, port) = broker
        .host_port()
        .inspect_err(|e| ctx.mark_failed(e.to_string()))?;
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
        let tls_config = crate::tls::build_tls_config(broker.tls_ca_cert.as_deref())
            .inspect_err(|e| ctx.mark_failed(e.to_string()))?;
        mqtt_opts.set_transport(rumqttc::Transport::tls_with_config(tls_config));
    }
    #[cfg(not(feature = "tls"))]
    if broker.is_tls() {
        let err = CamelError::Config(
            "mqtt: mqtts:// requires the 'tls' feature on camel-component-mqtt".into(),
        );
        ctx.mark_failed(err.to_string());
        return Err(err);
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
    let mut ready = false;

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
                                    let err = CamelError::ProcessorError(e.to_string());
                                    ctx.mark_failed(err.to_string());
                                    return Err(err);
                                }
                            }
                        }
                        if !ready {
                            ctx.mark_ready();
                            ready = true;
                        }
                    }
                    Ok(Event::Incoming(Packet::Publish(publish))) => {
                        check_payload_len(publish.payload.len(), config.max_payload_bytes)?;

                        let exchange = build_exchange(&publish, &client_id);
                        match ack_decision(&config.ack_mode, publish.qos) {
                            AckDecision::NoAck => {
                                let result = tokio::select! {
                                    biased;
                                    _ = cancel_token.cancelled() => {
                                        info!(route_id = %route_id, "MQTT consumer shutting down during dispatch");
                                        break;
                                    }
                                    result = ctx.send(exchange) => result,
                                };
                                record_consume(&*runtime, result.is_err());
                                result?;
                            }
                            AckDecision::AckAfterSuccess => {
                                let result = tokio::select! {
                                    biased;
                                    _ = cancel_token.cancelled() => {
                                        info!(route_id = %route_id, "MQTT consumer shutting down during dispatch");
                                        break;
                                    }
                                    result = ctx.send_and_wait(exchange) => result,
                                };
                                record_consume(&*runtime, result.is_err());
                                match result {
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
                        if !reconnect.should_retry(attempt.saturating_add(1)) {
                            runtime
                                .metrics()
                                .increment_errors(&route_id, "e:mqtt:reconnect-exhaustion");
                            // log-policy: system-broken
                            error!(
                                route_id = %route_id,
                                attempt,
                                error = %e,
                                "MQTT consumer reconnect attempts exhausted"
                            );
                            let message = format!(
                                "mqtt consumer: reconnect attempts exhausted after {attempt} retries: {e}"
                            );
                            ctx.mark_failed(message.clone());
                            return Err(CamelError::ProcessorError(message));
                        }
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
    use tokio::sync::Notify;
    use tokio::sync::mpsc;
    use tokio::time::timeout;

    use camel_api::Exchange;
    use camel_api::Value;
    use camel_component_api::{ExchangeEnvelope, NoopRuntimeObservability};

    use crate::config::{AckMode, MqttBrokerConfig, MqttEndpointConfig, QosLevel};
    use crate::headers::CAMEL_MQTT_DUPLICATE;
    use crate::headers::CAMEL_MQTT_PACKET_ID;
    use crate::test_broker::AfterSubAck;
    use crate::test_broker::FakeMqttBroker;
    use crate::test_broker::MultiSessionBroker;
    use crate::test_broker::PublishSpec;
    use crate::test_broker::SessionScript;
    use crate::test_broker::SessionTermination;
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
    pub(super) const JOIN_TIMEOUT: Duration = Duration::from_secs(5);
    pub(super) const DELIVERY_TIMEOUT: Duration = Duration::from_secs(10);

    pub(super) type LoopResult = Result<(), CamelError>;
    pub(super) type BrokerResult = Result<(), String>;
    pub(super) type DrainOutcome = Result<(LoopResult, BrokerResult), String>;

    pub(super) fn manual_qos1_config(ack_mode: AckMode) -> MqttEndpointConfig {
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

    pub(super) fn broker_config(addr: SocketAddr) -> MqttBrokerConfig {
        MqttBrokerConfig {
            url: format!("mqtt://{addr}"),
            username: None,
            password: None,
            tls_ca_cert: None,
        }
    }

    pub(super) enum Pipeline {
        SucceedAll,
        FailAt(u16, &'static str),
        /// Forward each envelope (including its reply sender) to the test
        /// instead of auto-replying.
        Held {
            tx: mpsc::Sender<ExchangeEnvelope>,
        },
    }

    pub(super) fn spawn_pipeline(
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
                if let Pipeline::Held { tx } = &mode {
                    match timeout(TASK_TIMEOUT, tx.send(envelope)).await {
                        Ok(Ok(())) => continue,
                        Ok(Err(_)) | Err(_) => break,
                    }
                }
                ordinal = ordinal.saturating_add(1);
                let ExchangeEnvelope {
                    exchange, reply_tx, ..
                } = envelope;
                let fail_marker = match &mode {
                    Pipeline::SucceedAll => None,
                    Pipeline::FailAt(target, marker) if *target == ordinal => Some(*marker),
                    Pipeline::FailAt(..) => None,
                    Pipeline::Held { .. } => None,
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

    pub(super) fn zero_delay_retry() -> NetworkRetryPolicy {
        NetworkRetryPolicy {
            enabled: true,
            max_attempts: 0,
            initial_delay: Duration::ZERO,
            max_delay: Duration::ZERO,
            jitter_factor: 0.0,
            ..NetworkRetryPolicy::default()
        }
    }

    pub(super) async fn drive_loop(
        config: MqttEndpointConfig,
        broker: MqttBrokerConfig,
        cancel: CancellationToken,
        mode: Pipeline,
        reconnect: NetworkRetryPolicy,
        runtime: Arc<dyn RuntimeObservability>,
    ) -> (
        JoinHandle<Result<(), CamelError>>,
        JoinHandle<()>,
        Arc<AtomicUsize>,
    ) {
        let (tx, rx) = mpsc::channel(64);
        let counter = Arc::new(AtomicUsize::new(0));
        let ctx = ConsumerContext::new(tx, cancel.clone(), "route".to_string());
        let pipeline_handle = spawn_pipeline(rx, Arc::clone(&counter), mode);
        let client_id = config
            .client_id_override
            .clone()
            .unwrap_or_else(|| "test-client".to_string());
        let loop_handle = tokio::spawn(run_consumer_loop(
            config,
            broker,
            client_id,
            reconnect,
            ctx,
            cancel,
            runtime,
            "route".to_string(),
        ));
        (loop_handle, pipeline_handle, counter)
    }

    pub(super) async fn wait_notified_bounded(notify: &Notify, label: &str) -> Result<(), String> {
        match timeout(DELIVERY_TIMEOUT, notify.notified()).await {
            Ok(()) => Ok(()),
            Err(_) => Err(format!(
                "{label}: timed out waiting for broker notification"
            )),
        }
    }

    pub(super) async fn recv_held_bounded(
        rx: &mut mpsc::Receiver<ExchangeEnvelope>,
        label: &str,
    ) -> Result<ExchangeEnvelope, String> {
        match timeout(DELIVERY_TIMEOUT, rx.recv()).await {
            Ok(Some(envelope)) => Ok(envelope),
            Ok(None) => Err(format!("{label}: held pipeline channel closed")),
            Err(_) => Err(format!("{label}: timed out waiting for held dispatch")),
        }
    }

    fn mqtt_header(exchange: &Exchange, name: &str) -> Result<String, String> {
        match exchange.input.headers.get(name) {
            Some(Value::String(value)) => Ok(value.clone()),
            Some(other) => Err(format!("header {name} is not a string: {other:?}")),
            None => Err(format!("missing header {name}")),
        }
    }

    pub(super) async fn poll_until_bounded(
        duration: Duration,
        mut condition: impl FnMut() -> bool,
    ) -> bool {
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

    pub(super) async fn join_loop_bounded(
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

    pub(super) async fn join_pipeline_bounded(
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

    pub(super) async fn join_broker_bounded(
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

    pub(super) async fn cleanup_all(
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
            NetworkRetryPolicy::default(),
            Arc::new(NoopRuntimeObservability),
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
            NetworkRetryPolicy::default(),
            Arc::new(NoopRuntimeObservability),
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
            NetworkRetryPolicy::default(),
            Arc::new(NoopRuntimeObservability),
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

    /// Startup broker outage: session zero rejects CONNECT before CONNACK,
    /// the consumer retries with zero delay, and session one completes
    /// CONNACK/SUBACK once the recovery gate opens. Zero deliveries are
    /// observed before the gate; afterwards one delivery, PUBACK `[1]`, and a
    /// bounded cancel/join with clean broker EOF. This proves recovery, not a
    /// startup readiness guarantee.
    #[tokio::test]
    async fn consumer_recovers_after_startup_broker_unavailable() {
        let broker = MultiSessionBroker::bind().await;
        let rejected = Arc::new(Notify::new());
        let recovery_gate = Arc::new(Notify::new());
        let scripts = vec![
            SessionScript::RejectBeforeConnAck {
                rejected: Arc::clone(&rejected),
            },
            SessionScript::Accept {
                session_present: false,
                connack_gate: Some(Arc::clone(&recovery_gate)),
                publishes: vec![PublishSpec::new(
                    "drain/test",
                    1,
                    QoS::AtLeastOnce,
                    false,
                    "m1",
                )],
                termination: SessionTermination::UntilEof,
            },
        ];
        let mut broker_handle = Some(broker.serve(scripts));
        let cancel = CancellationToken::new();
        let (loop_handle, pipeline_handle, counter) = drive_loop(
            manual_qos1_config(AckMode::Manual),
            broker_config(broker.addr()),
            cancel.clone(),
            Pipeline::SucceedAll,
            zero_delay_retry(),
            Arc::new(NoopRuntimeObservability),
        )
        .await;
        let mut loop_handle = Some(loop_handle);
        let mut pipeline_handle = Some(pipeline_handle);

        let outcome: DrainOutcome = async {
            wait_notified_bounded(&rejected, "session-zero rejection")
                .await
                .map_err(|reason| format!("stage offline-observation: {reason}"))?;
            let deliveries_before_gate = counter.load(Ordering::SeqCst);
            if deliveries_before_gate != 0 {
                return Err(format!(
                    "stage zero-deliveries: expected zero pipeline deliveries before recovery gate, got {deliveries_before_gate}"
                ));
            }
            recovery_gate.notify_one();
            if !poll_until_bounded(DELIVERY_TIMEOUT, || counter.load(Ordering::SeqCst) == 1).await {
                return Err("stage wait-for-delivery: expected one delivery after gate".to_string());
            }
            if !poll_until_bounded(JOIN_TIMEOUT, || {
                broker
                    .records()
                    .get(1)
                    .is_some_and(|record| record.puback_pkids == vec![1])
            })
            .await
            {
                return Err(format!(
                    "stage wait-for-puback: expected PUBACK [1], records={:?}",
                    broker.records()
                ));
            }
            cancel.cancel();
            let loop_result = join_loop_bounded(&mut loop_handle, JOIN_TIMEOUT)
                .await
                .map_err(|reason| format!("stage join-loop: {reason}"))?;
            if !poll_until_bounded(JOIN_TIMEOUT, || {
                broker
                    .records()
                    .get(1)
                    .is_some_and(|record| record.closed)
            })
            .await
            {
                return Err("stage wait-for-broker-eof: session one did not close".to_string());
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
                "consumer_recovers_after_startup_broker_unavailable diagnostics: \
                 stage_reached={reason}, delivered={}, records={:?}, fixture_health={:?}",
                counter.load(Ordering::SeqCst),
                broker.records(),
                broker.health(),
            );
            cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
        }
        assert!(
            outcome.is_ok(),
            "consumer_recovers_after_startup_broker_unavailable failed: {}",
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
        let records = broker.records();
        assert_eq!(records.len(), 2, "two sessions must be recorded");
        assert!(records[0].closed, "rejected session zero must record close");
        assert!(
            records[0].subscribe_pkids.is_empty(),
            "rejected session zero must not record SUBSCRIBE"
        );
        assert!(
            records[0].puback_pkids.is_empty(),
            "rejected session zero must not record PUBACK"
        );
        assert!(records[1].closed, "recovered session one must observe EOF");
        assert_eq!(
            records[1].puback_pkids,
            vec![1],
            "session-one PUBACK trace must be exactly [1]"
        );
    }

    /// Disconnect during processing: packet 1 is dispatched to a held route,
    /// the broker half-closes its write side after dispatch, and the test
    /// replies with the route error only after the half-close is observed.
    /// The client is blocked in route processing and does not detect the
    /// disconnect; this covers route-error cleanup without an ACK.
    #[tokio::test]
    async fn held_pipeline_disconnect_returns_route_error_without_puback() {
        let broker = MultiSessionBroker::bind().await;
        let dispatch_seen = Arc::new(Notify::new());
        let half_closed = Arc::new(Notify::new());
        let scripts = vec![SessionScript::Accept {
            session_present: false,
            connack_gate: None,
            publishes: vec![PublishSpec::new(
                "drain/test",
                1,
                QoS::AtLeastOnce,
                false,
                "m1",
            )],
            termination: SessionTermination::HalfCloseAfterDispatch {
                dispatch_seen: Arc::clone(&dispatch_seen),
                half_closed: Arc::clone(&half_closed),
            },
        }];
        let mut broker_handle = Some(broker.serve(scripts));
        let cancel = CancellationToken::new();
        let (held_tx, mut held_rx) = mpsc::channel(4);
        let (loop_handle, pipeline_handle, _) = drive_loop(
            manual_qos1_config(AckMode::Manual),
            broker_config(broker.addr()),
            cancel.clone(),
            Pipeline::Held { tx: held_tx },
            zero_delay_retry(),
            Arc::new(NoopRuntimeObservability),
        )
        .await;
        let mut loop_handle = Some(loop_handle);
        let mut pipeline_handle = Some(pipeline_handle);

        let outcome: DrainOutcome = async {
            let envelope = recv_held_bounded(&mut held_rx, "held route packet 1").await?;
            dispatch_seen.notify_one();
            wait_notified_bounded(&half_closed, "broker half-close")
                .await
                .map_err(|reason| format!("stage wait-half-close: {reason}"))?;
            let ExchangeEnvelope { reply_tx, .. } = envelope;
            let reply = reply_tx
                .ok_or_else(|| "stage reply: held dispatch has no reply sender".to_string())?;
            reply
                .send(Err(CamelError::ProcessorError(
                    "held-route-failure".to_string(),
                )))
                .map_err(|_| "stage reply: route reply receiver dropped".to_string())?;
            let loop_result = join_loop_bounded(&mut loop_handle, DELIVERY_TIMEOUT)
                .await
                .map_err(|reason| format!("stage join-loop: {reason}"))?;
            if !matches!(
                &loop_result,
                Err(CamelError::ProcessorError(message)) if message == "held-route-failure"
            ) {
                return Err(format!(
                    "stage validate-loop-error: unexpected result {loop_result:?}"
                ));
            }
            if !poll_until_bounded(JOIN_TIMEOUT, || {
                broker.records().first().is_some_and(|record| record.closed)
            })
            .await
            {
                return Err("stage wait-for-broker-eof: session zero did not close".to_string());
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
                "held_pipeline_disconnect_returns_route_error_without_puback diagnostics: \
                 stage_reached={reason}, records={:?}, fixture_health={:?}",
                broker.records(),
                broker.health(),
            );
            cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
        }
        assert!(
            outcome.is_ok(),
            "held_pipeline_disconnect_returns_route_error_without_puback failed: {}",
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
                Err(CamelError::ProcessorError(message)) if message == "held-route-failure"
            ),
            "loop must return the held route error, got {loop_result:?}"
        );
        assert_eq!(broker_result, Ok(()), "broker script must end cleanly");
        assert_eq!(
            broker.health(),
            Some(Ok(())),
            "fixture health must be clean"
        );
        let records = broker.records();
        assert_eq!(records.len(), 1, "one session must be recorded");
        assert!(records[0].closed, "broker must observe clean EOF");
        assert!(
            records[0].puback_pkids.is_empty(),
            "no PUBACK may be recorded through broker script completion, got {:?}",
            records[0].puback_pkids
        );
    }

    /// Persistent-session replay: session zero delivers packet 1 (`dup=false`),
    /// closes after dispatch, and only then is the held route completed `Ok`.
    /// Session one resumes the same client ID with a session-present CONNACK
    /// and replays packet 1 (`dup=true`). Scripted replay is not crash
    /// durability.
    ///
    /// The client library drops queued PUBACK requests across reconnect, so
    /// the late first-route ACK cannot replay on session one.
    #[tokio::test]
    async fn persistent_session_redelivers_after_connection_loss() {
        const CLIENT_ID: &str = "persistent-session-client";
        let broker = MultiSessionBroker::bind().await;
        let session_zero_dispatch = Arc::new(Notify::new());
        let session_zero_closed = Arc::new(Notify::new());
        let scripts = vec![
            SessionScript::Accept {
                session_present: false,
                connack_gate: None,
                publishes: vec![PublishSpec::new(
                    "drain/test",
                    1,
                    QoS::AtLeastOnce,
                    false,
                    "m1",
                )],
                termination: SessionTermination::CloseAfterDispatch {
                    dispatch_seen: Arc::clone(&session_zero_dispatch),
                    closed: Arc::clone(&session_zero_closed),
                },
            },
            SessionScript::Accept {
                session_present: true,
                connack_gate: None,
                publishes: vec![PublishSpec::new(
                    "drain/test",
                    1,
                    QoS::AtLeastOnce,
                    true,
                    "m1",
                )],
                termination: SessionTermination::UntilEof,
            },
        ];
        let mut broker_handle = Some(broker.serve(scripts));
        let mut config = manual_qos1_config(AckMode::Manual);
        config.client_id_override = Some(CLIENT_ID.to_string());
        let cancel = CancellationToken::new();
        let (held_tx, mut held_rx) = mpsc::channel(4);
        let (loop_handle, pipeline_handle, _) = drive_loop(
            config,
            broker_config(broker.addr()),
            cancel.clone(),
            Pipeline::Held { tx: held_tx },
            zero_delay_retry(),
            Arc::new(NoopRuntimeObservability),
        )
        .await;
        let mut loop_handle = Some(loop_handle);
        let mut pipeline_handle = Some(pipeline_handle);

        let outcome: DrainOutcome = async {
            let first = recv_held_bounded(&mut held_rx, "session-zero held dispatch").await?;
            let first_pkid = mqtt_header(&first.exchange, CAMEL_MQTT_PACKET_ID)
                .map_err(|reason| format!("stage first-packet-id: {reason}"))?;
            let first_dup = mqtt_header(&first.exchange, CAMEL_MQTT_DUPLICATE)
                .map_err(|reason| format!("stage first-duplicate: {reason}"))?;
            if first_pkid != "1" || first_dup != "false" {
                return Err(format!(
                    "stage first-headers: expected packet id 1 and dup false, got id={first_pkid}, dup={first_dup}"
                ));
            }

            session_zero_dispatch.notify_one();
            wait_notified_bounded(&session_zero_closed, "session-zero close")
                .await
                .map_err(|reason| format!("stage close-session-zero: {reason}"))?;
            if !broker
                .records()
                .first()
                .is_some_and(|record| record.closed)
            {
                return Err(
                    "stage close-session-zero: broker did not mark session zero closed".to_string(),
                );
            }

            let ExchangeEnvelope {
                exchange: first_exchange,
                reply_tx: first_reply,
                ..
            } = first;
            let first_reply = first_reply
                .ok_or_else(|| "stage first-reply: held dispatch has no reply sender".to_string())?;
            first_reply
                .send(Ok(first_exchange))
                .map_err(|_| "stage first-reply: route reply receiver dropped".to_string())?;

            let second = recv_held_bounded(&mut held_rx, "session-one held redelivery").await?;
            let second_pkid = mqtt_header(&second.exchange, CAMEL_MQTT_PACKET_ID)
                .map_err(|reason| format!("stage second-packet-id: {reason}"))?;
            let second_dup = mqtt_header(&second.exchange, CAMEL_MQTT_DUPLICATE)
                .map_err(|reason| format!("stage second-duplicate: {reason}"))?;
            if second_pkid != "1" || second_dup != "true" {
                return Err(format!(
                    "stage second-headers: expected packet id 1 and dup true, got id={second_pkid}, dup={second_dup}"
                ));
            }

            let records = broker.records();
            if records.len() != 2 {
                return Err(format!(
                    "stage records: expected two session records, got {}",
                    records.len()
                ));
            }
            if records[0].client_id.as_deref() != Some(CLIENT_ID)
                || records[1].client_id.as_deref() != Some(CLIENT_ID)
            {
                return Err(format!(
                    "stage client-id: expected stable client id {CLIENT_ID}, got {:?} then {:?}",
                    records[0].client_id, records[1].client_id
                ));
            }
            if records[0].subscribe_pkids.len() != 1 {
                return Err(format!(
                    "stage session-zero-subscribe: expected one SUBSCRIBE, got {:?}",
                    records[0].subscribe_pkids
                ));
            }
            if !records[1].subscribe_pkids.is_empty() {
                return Err(format!(
                    "stage resubscribe: session one sent SUBSCRIBE packet IDs {:?}",
                    records[1].subscribe_pkids
                ));
            }
            if !records[0].puback_pkids.is_empty() {
                return Err(format!(
                    "stage session-zero-puback: expected no PUBACK on session zero, got {:?}",
                    records[0].puback_pkids
                ));
            }
            if !records[1].puback_pkids.is_empty() {
                return Err(format!(
                    "stage session-one-puback-before-second-success: expected no PUBACK on session one before route two succeeds, got {:?}",
                    records[1].puback_pkids
                ));
            }

            let ExchangeEnvelope {
                exchange: second_exchange,
                reply_tx: second_reply,
                ..
            } = second;
            let second_reply = second_reply.ok_or_else(|| {
                "stage second-reply: held redelivery has no reply sender".to_string()
            })?;
            second_reply
                .send(Ok(second_exchange))
                .map_err(|_| "stage second-reply: route reply receiver dropped".to_string())?;

            if !poll_until_bounded(DELIVERY_TIMEOUT, || {
                broker
                    .records()
                    .get(1)
                    .is_some_and(|record| record.puback_pkids == vec![1])
            })
            .await
            {
                return Err(format!(
                    "stage session-one-puback: expected session-one PUBACK [1], records={:?}",
                    broker.records()
                ));
            }

            cancel.cancel();
            let loop_result = join_loop_bounded(&mut loop_handle, JOIN_TIMEOUT)
                .await
                .map_err(|reason| format!("stage join-loop: {reason}"))?;
            if !poll_until_bounded(JOIN_TIMEOUT, || {
                broker
                    .records()
                    .get(1)
                    .is_some_and(|record| record.closed)
            })
            .await
            {
                return Err("stage wait-for-broker-eof: session one did not close".to_string());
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
                "persistent_session_redelivers_after_connection_loss diagnostics: \
                 stage_reached={reason}, records={:?}, fixture_health={:?}",
                broker.records(),
                broker.health(),
            );
            cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
        }
        assert!(
            outcome.is_ok(),
            "persistent_session_redelivers_after_connection_loss failed: {}",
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
        let records = broker.records();
        assert_eq!(records.len(), 2, "two sessions must be recorded");
        assert_eq!(
            records[0].client_id.as_deref(),
            Some(CLIENT_ID),
            "session zero client ID"
        );
        assert_eq!(
            records[1].client_id.as_deref(),
            Some(CLIENT_ID),
            "session one must reuse the same client ID"
        );
        assert_eq!(
            records[0].subscribe_pkids,
            vec![1],
            "session zero subscribes once"
        );
        assert!(
            records[1].subscribe_pkids.is_empty(),
            "session one must not resubscribe on a session-present CONNACK"
        );
        assert!(
            records[0].puback_pkids.is_empty(),
            "session zero must record no PUBACK, got {:?}",
            records[0].puback_pkids
        );
        assert_eq!(
            records[1].puback_pkids,
            vec![1],
            "session-one PUBACK trace must be exactly [1] once after the second success"
        );
        assert!(records[0].closed, "session zero must close");
        assert!(records[1].closed, "session one must observe clean EOF");
    }
}

#[cfg(test)]
#[path = "consumer_completion_tests.rs"]
mod completion_tests;
