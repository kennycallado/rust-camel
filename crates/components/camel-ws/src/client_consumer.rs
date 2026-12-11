//! Client-mode WebSocket consumer: connects out to a remote WebSocket
//! server and consumes frames as an inbound route source (`consumeAsClient`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use camel_api::InFlightGauge;
use camel_component_api::{
    Body as CamelBody, CamelError, ConcurrencyModel, Consumer, ConsumerContext,
    ConsumerStartupMode, Exchange, ExchangeEnvelope, InFlightClaim, Message as CamelMessage,
    NetworkRetryPolicy, RuntimeObservability, retry_async_cancelable,
};
use futures::SinkExt;
use futures::StreamExt;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_tungstenite::Connector;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::Message;
use tokio_util::sync::CancellationToken;

use crate::{WsClientConfig, is_retryable_ws_error, map_connect_error, redact_ws_url_for_log};

/// Connection lifecycle state published on the consumer's `watch` channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientConnState {
    /// Connect (or reconnect) attempt in flight.
    Connecting,
    /// WebSocket handshake completed; frames can flow.
    Connected,
    /// Connected previously; a transient failure triggered a reconnect.
    Reconnecting,
    /// Reconnect policy exhausted; consumer gave up connecting.
    Exhausted,
}

/// Concrete client-side stream type produced by
/// [`connect_ws_client_cancelable`].
type ClientWsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Everything the frame loop needs to re-establish the connection after a
/// disconnect. Owned by the spawned task; the request (URL +
/// `Sec-WebSocket-Protocol` headers) is cloned per reconnect so every
/// attempt re-sends the IDENTICAL upgrade request.
struct ReconnectPlan {
    request: http::Request<()>,
    url: String,
    connect_timeout: Duration,
    policy: NetworkRetryPolicy,
    connector: Option<Connector>,
}

/// How a connected receive session ended. The caller decides between
/// shutdown (`Cancelled`) and the reconnect path; only `IdleTimeout` is
/// logged at WARN, the ordinary disconnect causes stay at INFO.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionEnd {
    /// The peer closed the stream (EOF).
    Eof,
    /// A stream-level error surfaced from the read.
    StreamError,
    /// The peer sent a Close frame.
    CloseFrame,
    /// No frame of any kind arrived within the configured idle window.
    IdleTimeout,
    /// The consumer's cancellation token fired.
    Cancelled,
}

/// Liveness knobs threaded from [`WsClientConfig`] into the frame loop.
/// A zero value disables the corresponding mechanism.
struct LivenessConfig {
    /// Outgoing Ping cadence; zero constructs no ticker at all.
    heartbeat: Duration,
    /// Inbound silence window; zero arms no idle deadline.
    idle: Duration,
}

/// Deps the detached frame loop owns for its entire lifetime, captured at
/// spawn time — once `background_task_handle` transfers the task, the loop
/// runs unowned by `start()`.
struct FrameLoopDeps {
    sender: mpsc::Sender<ExchangeEnvelope>,
    route_id: String,
    runtime: Arc<dyn RuntimeObservability>,
    max_message_size: u32,
    plan: ReconnectPlan,
    conn_state_tx: watch::Sender<ClientConnState>,
    /// rc-nftni (drainclaim): context-global gauge captured at start;
    /// every frame envelope mints its claim at acceptance in
    /// [`receive_until_disconnect`].
    in_flight: Option<Arc<InFlightGauge>>,
    /// Heartbeat and idle liveness knobs; a fresh value per connected
    /// session.
    liveness: LivenessConfig,
}

/// Private lifecycle gate: rejects double `start` and makes `stop` idempotent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LifecycleState {
    Created,
    Running,
    Stopped,
}

/// Event-driven consumer bound to an upstream WebSocket server.
///
/// The consumer connects out to the configured server, publishes its
/// connection lifecycle on the shared `conn_state_tx` watch channel, and runs
/// its receive loop as a background task owned by the Runtime (ADR-0007
/// supervision via [`Consumer::background_task_handle`]).
pub struct WsClientConsumer {
    cfg: WsClientConfig,
    runtime: Arc<dyn RuntimeObservability>,
    conn_state_tx: watch::Sender<ClientConnState>,
    /// Optional TLS connector for `wss://` targets. `None` (production)
    /// makes tungstenite build a rustls config from the native root store
    /// (enabled via the `rustls-tls-native-roots` feature).
    connector: Option<Connector>,
    cancel: Option<CancellationToken>,
    task: Option<JoinHandle<Result<(), CamelError>>>,
    state: LifecycleState,
}

impl WsClientConsumer {
    /// Create a client consumer in the `Created` state, seeding the
    /// connection-state channel with [`ClientConnState::Connecting`].
    pub fn new(
        cfg: WsClientConfig,
        runtime: Arc<dyn RuntimeObservability>,
        conn_state_tx: watch::Sender<ClientConnState>,
    ) -> Self {
        // `send_replace` ignores receiver presence, so the seed never fails.
        conn_state_tx.send_replace(ClientConnState::Connecting);
        Self {
            cfg,
            runtime,
            conn_state_tx,
            connector: None,
            cancel: None,
            task: None,
            state: LifecycleState::Created,
        }
    }

    /// Test-only TLS connector injection (e.g. a rustls config trusting the
    /// committed test fixtures); production constructors leave the stored
    /// connector as `None`.
    #[cfg(test)]
    pub(crate) fn with_connector(mut self, connector: Connector) -> Self {
        self.connector = Some(connector);
        self
    }
}

#[async_trait]
impl Consumer for WsClientConsumer {
    async fn start(&mut self, ctx: ConsumerContext) -> Result<(), CamelError> {
        if self.state == LifecycleState::Running {
            return Err(CamelError::EndpointCreationFailed(
                "WebSocket client consumer already started".into(),
            ));
        }

        tracing::debug!(
            url = %redact_ws_url_for_log(&format!(
                "{}://{}:{}{}",
                self.cfg.inner.scheme, self.cfg.inner.host, self.cfg.inner.port, self.cfg.inner.path
            )),
            "WebSocket client consumer connecting"
        );

        self.conn_state_tx.send_replace(ClientConnState::Connecting);

        let inner = &self.cfg.inner;
        let url = format!(
            "{}://{}:{}{}",
            inner.scheme, inner.host, inner.port, inner.path
        );
        let mut request = url.clone().into_client_request().map_err(|e| {
            CamelError::EndpointCreationFailed(format!("WebSocket request error: {e}"))
        })?;

        // Add Sec-WebSocket-Protocol header if subprotocols configured (WS-007)
        if !inner.subprotocols.is_empty() {
            let proto_value = inner.subprotocols.join(", ");
            if let (Ok(name), Ok(val)) = (
                http::header::HeaderName::from_bytes(b"Sec-WebSocket-Protocol"),
                http::header::HeaderValue::from_str(&proto_value),
            ) {
                request.headers_mut().insert(name, val);
            }
        }

        let cancel = ctx.cancel_token();
        let metrics = self.runtime.metrics();
        match connect_ws_client_cancelable(
            request.clone(),
            &url,
            inner.connect_timeout,
            &inner.reconnect_policy,
            &cancel,
            Some(metrics.as_ref()),
            self.connector.clone(),
        )
        .await
        {
            Err(err) if cancel.is_cancelled() => {
                // Shutdown raced the connect — that is not exhaustion.
                Err(err)
            }
            Err(err) => {
                // Fail-loud start: reset to Created so a fresh start can be
                // attempted after a transient outage.
                self.state = LifecycleState::Created;
                self.conn_state_tx.send_replace(ClientConnState::Exhausted);
                Err(err)
            }
            Ok(stream) => {
                ctx.mark_ready();
                self.conn_state_tx.send_replace(ClientConnState::Connected);
                let sender = ctx.sender();
                // rc-nftni: capture the counter once; frame envelopes mint
                // claims at their acceptance dequeue in the frame loop.
                let in_flight = ctx.in_flight_counter();
                let route_id = ctx.route_id().to_string();
                let runtime = Arc::clone(&self.runtime);
                let max_message_size = self.cfg.inner.max_message_size;
                // The task owns the whole reconnect loop: it re-sends the
                // SAME request (URL + Sec-WebSocket-Protocol) on every
                // reconnect and publishes lifecycle transitions on the
                // cloned watch sender.
                let task: JoinHandle<Result<(), CamelError>> = tokio::spawn(run_frame_loop(
                    stream,
                    FrameLoopDeps {
                        sender,
                        route_id,
                        runtime,
                        max_message_size,
                        plan: ReconnectPlan {
                            request,
                            url,
                            connect_timeout: inner.connect_timeout,
                            policy: inner.reconnect_policy.clone(),
                            connector: self.connector.clone(),
                        },
                        conn_state_tx: self.conn_state_tx.clone(),
                        in_flight,
                        liveness: LivenessConfig {
                            heartbeat: inner.heartbeat_interval,
                            idle: inner.idle_timeout,
                        },
                    },
                    cancel.clone(),
                ));
                self.task = Some(task);
                self.cancel = Some(cancel);
                self.state = LifecycleState::Running;
                Ok(())
            }
        }
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        if self.state == LifecycleState::Stopped {
            return Ok(());
        }
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        // Await the receive task only while it is still locally owned — once
        // `background_task_handle` transferred it, the Runtime supervises it.
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
        self.state = LifecycleState::Stopped;
        Ok(())
    }

    fn concurrency_model(&self) -> ConcurrencyModel {
        ConcurrencyModel::Sequential
    }

    fn startup_mode(&self) -> ConsumerStartupMode {
        ConsumerStartupMode::Explicit
    }

    fn background_task_handle(&mut self) -> Option<JoinHandle<Result<(), CamelError>>> {
        self.task.take()
    }
}

/// Connect to a WebSocket server as a client, honouring a
/// [`CancellationToken`] before the retry sequence starts and during
/// inter-attempt backoff (via
/// [`camel_component_api::retry_async_cancelable`]).
///
/// Mirrors the producer's [`crate::connect_ws_with_retry`] request-clone +
/// timeout + error-mapping pattern, but the caller owns cancellation and the
/// connect metrics (`attempts` + exhaustion error) ride exclusively on
/// `metrics` — no `record_component_operation` here.
pub(crate) async fn connect_ws_client_cancelable<R>(
    request: R,
    url: &str,
    connect_timeout: Duration,
    policy: &NetworkRetryPolicy,
    cancel: &CancellationToken,
    metrics: Option<&dyn camel_api::MetricsCollector>,
    connector: Option<Connector>,
) -> Result<ClientWsStream, CamelError>
where
    R: IntoClientRequest + Unpin + Clone,
{
    let url_owned = url.to_string();
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(CamelError::ProcessorError(
            "WebSocket client connect cancelled".into(),
        )),
        result = retry_async_cancelable(
            policy,
            "ws",
            "connect",
            || {
                let r = request.clone();
                let url = url_owned.clone();
                let connector = connector.clone();
                async move {
                    match tokio::time::timeout(
                        connect_timeout,
                        tokio_tungstenite::connect_async_tls_with_config(
                            r, None, false, connector,
                        ),
                    )
                    .await
                    {
                        Ok(Ok((stream, _))) => Ok(stream),
                        Ok(Err(e)) => Err(map_connect_error(e, &url)),
                        Err(_) => Err(CamelError::ProcessorError(format!(
                            "WebSocket connect timeout ({connect_timeout:?}) to {}",
                            redact_ws_url_for_log(&url)
                        ))),
                    }
                }
            },
            is_retryable_ws_error,
            cancel,
            metrics,
        ) => result,
    }
}

/// Frame receive loop with reconnect: reads WebSocket frames until
/// cancellation, EOF, a stream error, a Close frame, or idle expiry, mapping
/// each data frame to an `ExchangeEnvelope` dispatched through `sender`.
///
/// Every disconnect path (`None` / `Err` / `Close` / `IdleTimeout`)
/// publishes `Reconnecting` and runs ONE fresh bounded reconnect sequence
/// through [`connect_ws_client_cancelable`] with the SAME request (URL +
/// `Sec-WebSocket-Protocol`) every time. On success the loop publishes
/// `Connected` and re-enters the receive session with the new stream; on
/// exhaustion it publishes `Exhausted` and returns `Err` so route supervision
/// sees the failure (ADR-0007). Cancellation during the sequence maps to a
/// clean `Ok(())` shutdown exit — shutdown is not exhaustion.
async fn run_frame_loop(
    mut stream: ClientWsStream,
    deps: FrameLoopDeps,
    cancel: CancellationToken,
) -> Result<(), CamelError> {
    loop {
        let outcome = receive_until_disconnect(&mut stream, &deps, &cancel).await;
        // Category (b′) per ADR-0012: locally terminal dispatch failure —
        // surface it to route supervision instead of reconnecting.
        let end = outcome?;
        if cancel.is_cancelled() {
            return Ok(());
        }
        match end {
            // The one WARN: an idle-driven loss is the operator-actionable
            // half-open-connection signature (naming interval + URL).
            SessionEnd::IdleTimeout => tracing::warn!(
                idle = ?deps.liveness.idle,
                url = %redact_ws_url_for_log(&deps.plan.url),
                "WebSocket client consumer idle timeout: no frame of any kind within the idle window; reconnecting"
            ),
            // Eof / stream error / polite Close: routine disconnect causes,
            // INFO as before (WARN here would flood).
            SessionEnd::Eof | SessionEnd::StreamError | SessionEnd::CloseFrame => tracing::info!(
                url = %redact_ws_url_for_log(&deps.plan.url),
                "WebSocket client consumer disconnected; reconnecting"
            ),
            // Cancellation is shutdown, not a reconnect (also short-circuits
            // via the `cancel.is_cancelled()` check above).
            SessionEnd::Cancelled => return Ok(()),
        }
        deps.conn_state_tx
            .send_replace(ClientConnState::Reconnecting);
        let metrics = deps.runtime.metrics();
        match connect_ws_client_cancelable(
            deps.plan.request.clone(),
            &deps.plan.url,
            deps.plan.connect_timeout,
            &deps.plan.policy,
            &cancel,
            Some(metrics.as_ref()),
            deps.plan.connector.clone(),
        )
        .await
        {
            Ok(next) => {
                stream = next;
                deps.conn_state_tx.send_replace(ClientConnState::Connected);
            }
            Err(err) => {
                if cancel.is_cancelled() {
                    // Shutdown raced the reconnect sequence — that is not
                    // exhaustion.
                    return Ok(());
                }
                tracing::warn!(
                    error = %err,
                    "WebSocket client consumer reconnect policy exhausted"
                );
                deps.conn_state_tx.send_replace(ClientConnState::Exhausted);
                return Err(CamelError::ProcessorError(
                    "WebSocket client consumer reconnect policy exhausted".into(),
                ));
            }
        }
    }
}

/// One connected receive session: reads frames from `stream` until
/// cancellation, EOF, a stream error, a Close frame, or idle expiry.
/// Returns `Ok(SessionEnd)` on all disconnect paths (the caller decides
/// between shutdown and reconnect, and which log level each cause gets);
/// `Err` only on locally terminal dispatch failure (ADR-0012 category b′).
///
/// Send shape (at-most-one in-flight send, no busy loop): each read frame is
/// parked in `pending` and the loop's `select!` drains exactly that one send
/// before the frame arm is re-enabled, so reads pause while the channel is
/// full (backpressure) and the next frame is never touched mid-delivery.
/// Cancellation wins over a pending send because the cancel arm is first
/// under `biased;`.
///
/// Idle deadline (anchored, not per-pass): the window is measured from the
/// last INBOUND frame (or session establishment), so the consumer's own
/// outgoing Pings cannot extend it. While a delivery is pending the read and
/// idle arms are disabled (the window pauses) and the anchor is reset when
/// the delivery completes — local backpressure is not peer death.
///
/// Heartbeat: a ticker created ONCE per connected session (lazily, only
/// when `heartbeat > 0`) sends a Ping each interval. Its first tick
/// completes immediately, mirroring the server-side heartbeat. The tick arm
/// is gated on `to_send.is_none()`: a pending application-frame delivery
/// wins and the tick is skipped, never interleaved mid-delivery. A failed
/// Ping write IS a connection loss and ends the session as
/// [`SessionEnd::StreamError`].
async fn receive_until_disconnect(
    stream: &mut ClientWsStream,
    deps: &FrameLoopDeps,
    cancel: &CancellationToken,
) -> Result<SessionEnd, CamelError> {
    let mut pending: Option<ExchangeEnvelope> = None;
    let mut last_inbound = tokio::time::Instant::now();
    // Zero heartbeat = no interval at all. `Delay` (not tokio's default
    // `Burst`): after a backpressure park, emit one immediate catch-up tick
    // and then resume at the interval.
    let mut ticker = (deps.liveness.heartbeat > Duration::ZERO).then(|| {
        let mut ticker = tokio::time::interval(deps.liveness.heartbeat);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker
    });
    loop {
        // Park at most one envelope; the select drains exactly this send.
        let to_send = pending.take();
        // Overflow (an absurd idleTimeoutMs) arms nothing: `Instant + Duration`
        // panics on overflow; rejecting the value is a bd follow-up.
        let idle_deadline = if deps.liveness.idle > Duration::ZERO {
            last_inbound.checked_add(deps.liveness.idle)
        } else {
            None
        };
        let idle_armed = to_send.is_none() && idle_deadline.is_some();
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                let _ = stream.close(None).await;
                return Ok(SessionEnd::Cancelled);
            }
            send = async {
                match to_send {
                    Some(env) => deps.sender.send(env).await,
                    None => std::future::pending().await,
                }
            } => match send {
                Ok(()) => {
                    deps.runtime.component_metrics("ws").observe("frame", false);
                    // Delivery completed: the idle window restarts.
                    last_inbound = tokio::time::Instant::now();
                }
                Err(_) => {
                    // Category (b′) per ADR-0012: locally terminal dispatch
                    // failure — the pipeline receiver is gone and this return
                    // is the only signal.
                    deps.runtime.component_metrics("ws").observe("frame", true);
                    deps.runtime
                        .metrics()
                        .increment_errors(&deps.route_id, "b-prime:ws:client-dispatch");
                    return Err(CamelError::ChannelClosed);
                }
            },
            frame = stream.next(), if to_send.is_none() => match frame {
                None => return Ok(SessionEnd::Eof),
                Some(Err(e)) => {
                    tracing::warn!(
                        error = %e,
                        "WebSocket client consumer stream error"
                    );
                    return Ok(SessionEnd::StreamError);
                }
                Some(Ok(msg)) => {
                    // ANY inbound frame — data, Ping, Pong, Frame, Close —
                    // is proof of life: reset the idle clock before the kind
                    // dispatch (the `continue` arms included).
                    last_inbound = tokio::time::Instant::now();
                    let (body, message_type, len) = match msg {
                        Message::Text(t) => {
                            let len = t.len();
                            (CamelBody::Text(t.to_string()), "text", len)
                        }
                        Message::Binary(b) => {
                            let len = b.len();
                            (CamelBody::Bytes(b), "binary", len)
                        }
                        // Transparent: tungstenite answers pings while the stream
                        // is read, and control frames never become exchanges.
                        Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
                        Message::Close(_) => return Ok(SessionEnd::CloseFrame),
                    };
                    if len > deps.max_message_size as usize {
                        tracing::warn!(
                            size = len,
                            max = deps.max_message_size,
                            "WebSocket client frame exceeds maxMessageSize; dropping frame"
                        );
                        deps.runtime
                            .metrics()
                            .increment_errors(&deps.route_id, "e:ws:client-frame-drop");
                        continue;
                    }
                    let mut message = CamelMessage::new(body);
                    message.set_header("CamelWsMessageType", message_type);
                    pending = Some(ExchangeEnvelope {
                        exchange: Exchange::new(message),
                        reply_tx: None,
                        // rc-nftni: mint at acceptance — the frame dequeue is
                        // where this consumer takes ownership of the wire
                        // message. The claim covers the pending-send park, the
                        // route channel, and the pipeline; a failed push or a
                        // cancelled pending send drops it (RAII rollback).
                        in_flight_claim: deps.in_flight.as_ref().map(InFlightClaim::attach),
                    });
                },
            },
            // Frame before idle under `biased;`: a buffered inbound frame is
            // proof of life and wins the tie against a just-expired deadline.
            _ = async {
                match idle_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            }, if idle_armed => {
                return Ok(SessionEnd::IdleTimeout);
            },
            // LAST: a pending delivery (send arm) and a buffered frame win
            // over the tick; with nothing else ready this sends one Ping per
            // interval. `last_inbound` is deliberately untouched — the
            // consumer's own Ping is not proof of the peer's life.
            _ = async {
                match ticker.as_mut() {
                    Some(t) => {
                        t.tick().await;
                    }
                    None => std::future::pending().await,
                }
            }, if to_send.is_none() => {
                // A failed Ping write is a connection loss; the caller's
                // existing reconnect block takes over.
                if stream
                    .send(Message::Ping(bytes::Bytes::new()))
                    .await
                    .is_err()
                {
                    return Ok(SessionEnd::StreamError);
                }
            },
        }
    }
}

#[cfg(test)]
#[path = "client_consumer_tests.rs"]
mod tests;
