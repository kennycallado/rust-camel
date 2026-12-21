//! Tests for the WebSocket client consumer (extracted from
//! `client_consumer.rs` per the 1k-line rule; keeps `super::` access to
//! the consumer internals).

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use camel_component_api::test_support::NoopRuntimeObservability;
use camel_component_api::{
    Body as CamelBody, Consumer, ConsumerContext, ExchangeEnvelope, NetworkRetryPolicy,
    RuntimeObservability, StartupReceiver, StartupSignal,
};
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::protocol::Message;
use tokio_util::sync::CancellationToken;

use super::{ClientConnState, WsClientConsumer, connect_ws_client_cancelable};
use crate::test_doubles::{CountingRuntime, RecordingMetrics};
use crate::{WsClientConfig, WsEndpointConfig};

/// A port on an ephemeral address that nothing listens on: bind, grab the
/// port, drop the listener.
fn unreachable_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

/// A URL on an ephemeral port that nothing listens on.
fn unreachable_url() -> String {
    format!("ws://127.0.0.1:{}/", unreachable_port())
}

#[tokio::test]
async fn connect_cancelable_returns_clean_on_cancel() {
    let policy = NetworkRetryPolicy {
        initial_delay: Duration::from_secs(5),
        ..NetworkRetryPolicy::default()
    };
    let cancel = CancellationToken::new();
    cancel.cancel();
    let url = unreachable_url();
    let start = Instant::now();
    let result = connect_ws_client_cancelable(
        url.clone(),
        &url,
        Duration::from_secs(1),
        &policy,
        &cancel,
        None,
        None,
    )
    .await;
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(100),
        "cancel must win before the 5s backoff, took {elapsed:?}"
    );
    let err = result.expect_err("cancelled connect must return Err");
    assert!(
        err.to_string().contains("cancelled"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn connect_cancelable_exhausts_to_err() {
    let policy = NetworkRetryPolicy {
        max_attempts: 2,
        initial_delay: Duration::from_millis(10),
        ..NetworkRetryPolicy::default()
    };
    let cancel = CancellationToken::new();
    let url = unreachable_url();
    let metrics = RecordingMetrics::new();
    let result = connect_ws_client_cancelable(
        url.clone(),
        &url,
        Duration::from_secs(1),
        &policy,
        &cancel,
        Some(&metrics),
        None,
    )
    .await;
    let err = result.expect_err("unreachable connect must exhaust to Err");
    assert!(
        err.to_string().contains("connection refused"),
        "expected the last attempt's error, got: {err}"
    );
    assert_eq!(
        *metrics.attempts.lock().unwrap(),
        vec![
            ("ws".to_string(), "connect".to_string()),
            ("ws".to_string(), "connect".to_string()),
        ],
        "max_attempts: 2 must record exactly two connect attempts"
    );
}

#[tokio::test]
async fn connect_cancelable_connects_when_reachable() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let _ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
    });
    let url = format!("ws://127.0.0.1:{port}/");
    let cancel = CancellationToken::new();
    let result = connect_ws_client_cancelable(
        url.clone(),
        &url,
        Duration::from_secs(2),
        &NetworkRetryPolicy::default(),
        &cancel,
        None,
        None,
    )
    .await;
    server.abort();
    let _stream = result.expect("reachable connect must return Ok(stream)");
}

// --- Task 1.3: WsClientConsumer lifecycle ---

/// Spawn a plain WebSocket server that accepts any number of connections,
/// holds each open until the peer disconnects, and never sends frames.
async fn spawn_push_ws_server(bind: &str) -> (SocketAddr, JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut ws = match tokio_tungstenite::accept_async(stream).await {
                    Ok(ws) => ws,
                    Err(_) => return,
                };
                // Hold the connection open until the peer goes away.
                while let Some(Ok(msg)) = ws.next().await {
                    if msg.is_close() {
                        break;
                    }
                }
            });
        }
    });
    (addr, handle)
}

/// Server variant that captures the upgrade request's
/// `Sec-WebSocket-Protocol` header before completing the handshake.
async fn spawn_protocol_capturing_server(
    bind: &str,
    captured: Arc<Mutex<Option<String>>>,
) -> (SocketAddr, JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            let mut ws = match tokio_tungstenite::accept_hdr_async(stream, {
                let captured = Arc::clone(&captured);
                // The callback's Err type is the API-forced
                // `http::Response<Option<String>>`; the large Err is
                // inherent to the accept_hdr_async signature.
                #[allow(clippy::result_large_err)]
                move |req: &http::Request<()>, mut resp: http::Response<()>| {
                    if let Some(proto) = req.headers().get("Sec-WebSocket-Protocol") {
                        let value = proto.to_str().unwrap_or_default().to_string();
                        *captured.lock().unwrap() = Some(value.clone());
                        // Echo the selected protocol like a real server:
                        // tungstenite's client rejects a 101 that offers
                        // no subprotocol after the client proposed one.
                        if let Ok(val) = http::HeaderValue::from_str(&value) {
                            resp.headers_mut().insert("Sec-WebSocket-Protocol", val);
                        }
                    }
                    Ok(resp)
                }
            })
            .await
            {
                Ok(ws) => ws,
                Err(_) => return,
            };
            while let Some(Ok(msg)) = ws.next().await {
                if msg.is_close() {
                    break;
                }
            }
        }
    });
    (addr, handle)
}

/// Loopback client config with small timeouts and a fast bounded retry
/// policy so lifecycle tests stay quick and deterministic.
fn client_cfg(port: u16, subprotocols: Vec<String>) -> WsClientConfig {
    WsEndpointConfig {
        scheme: "ws".into(),
        host: "127.0.0.1".into(),
        port,
        path: "/".into(),
        connect_timeout: Duration::from_millis(500),
        subprotocols,
        reconnect_policy: NetworkRetryPolicy {
            enabled: true,
            max_attempts: 2,
            initial_delay: Duration::from_millis(10),
            ..NetworkRetryPolicy::default()
        },
        ..WsEndpointConfig::default()
    }
    .client_config()
}

/// Build a `ConsumerContext` exactly as the runtime does: channel +
/// cancel token + route id, with the controller's startup signal installed.
fn make_ctx(token: CancellationToken) -> (ConsumerContext, StartupReceiver) {
    let (tx, _rx) = mpsc::channel::<ExchangeEnvelope>(16);
    let (signal, receiver) = StartupSignal::pair();
    let ctx = ConsumerContext::new(tx, token, "r1".into()).with_startup(signal);
    (ctx, receiver)
}

#[tokio::test]
async fn client_consumer_start_marks_ready_and_connects() {
    let (addr, server) = spawn_push_ws_server("127.0.0.1:0").await;
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg(addr.port(), Vec::new()),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    assert_eq!(
        *state_rx.borrow(),
        ClientConnState::Connecting,
        "conn state must be seeded Connecting"
    );

    let (ctx, receiver) = make_ctx(CancellationToken::new());
    consumer.start(ctx).await.expect("start must succeed");

    tokio::time::timeout(Duration::from_secs(1), async move {
        while *state_rx.borrow_and_update() != ClientConnState::Connected {
            state_rx.changed().await.expect("conn_state_tx alive");
        }
    })
    .await
    .expect("Connected must be observed within 1s");

    tokio::time::timeout(Duration::from_secs(1), receiver.await_ready())
        .await
        .expect("startup signal must resolve within 1s")
        .expect("startup must be Ok after mark_ready");

    server.abort();
}

#[tokio::test]
async fn client_consumer_unreachable_fails_start() {
    // Grab a free port, then drop the listener so nothing accepts.
    let port = unreachable_port();

    let (state_tx, state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg(port, Vec::new()),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );

    let (ctx, _receiver) = make_ctx(CancellationToken::new());
    let err = consumer
        .start(ctx)
        .await
        .expect_err("unreachable start must fail");
    assert!(
        !err.to_string().contains("already started"),
        "unexpected double-start rejection: {err}"
    );
    assert_eq!(
        *state_rx.borrow(),
        ClientConnState::Exhausted,
        "failed start must publish Exhausted"
    );

    // A failed start resets to Created: a second start re-attempts the
    // connect (and fails again) instead of being rejected as a double start.
    let (ctx, _receiver) = make_ctx(CancellationToken::new());
    let err2 = consumer
        .start(ctx)
        .await
        .expect_err("second start must re-attempt and fail");
    assert!(
        !err2.to_string().contains("already started"),
        "second start after failure must be allowed, got: {err2}"
    );
    assert_eq!(*state_rx.borrow(), ClientConnState::Exhausted);
}

#[tokio::test]
async fn client_consumer_double_start_rejected() {
    let (addr, server) = spawn_push_ws_server("127.0.0.1:0").await;
    let (state_tx, _state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg(addr.port(), Vec::new()),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let (ctx, _receiver) = make_ctx(CancellationToken::new());
    consumer.start(ctx).await.expect("first start must succeed");

    let (ctx2, _receiver2) = make_ctx(CancellationToken::new());
    let err = consumer
        .start(ctx2)
        .await
        .expect_err("double start must be rejected");
    assert!(
        err.to_string().contains("already started"),
        "unexpected error: {err}"
    );

    // The first task is unaffected: still transferable for Runtime
    // supervision. (Since Task 1.4 the task is a live receive loop, so
    // it exits only on shutdown — verified via stop() below.)
    assert!(consumer.background_task_handle().is_some());
    consumer.stop().await.expect("stop must cancel the loop");
    server.abort();
}

#[tokio::test]
async fn client_consumer_stop_idempotent() {
    let (addr, server) = spawn_push_ws_server("127.0.0.1:0").await;
    let (state_tx, _state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg(addr.port(), Vec::new()),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let (ctx, _receiver) = make_ctx(CancellationToken::new());
    consumer.start(ctx).await.expect("start must succeed");

    // At-most-once transfer of the background task handle.
    assert!(consumer.background_task_handle().is_some());
    assert!(consumer.background_task_handle().is_none());

    consumer.stop().await.expect("first stop must succeed");
    consumer
        .stop()
        .await
        .expect("second stop must be an idempotent Ok");
    server.abort();
}

#[tokio::test]
async fn client_consumer_shutdown_while_receiving() {
    let (addr, server) = spawn_push_ws_server("127.0.0.1:0").await;
    let (state_tx, state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg(addr.port(), Vec::new()),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let token = CancellationToken::new();
    let (ctx, _receiver) = make_ctx(token.clone());
    consumer.start(ctx).await.expect("start must succeed");

    let handle = consumer
        .background_task_handle()
        .expect("task handle must be present");
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), handle)
        .await
        .expect("consumer task must exit within 1s of cancellation")
        .expect("no join error");
    result.expect("consumer task must exit Ok on shutdown");
    assert_eq!(*state_rx.borrow(), ClientConnState::Connected);
    server.abort();
}

#[tokio::test]
async fn subprotocol_header_sent_on_connect() {
    let captured: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let (addr, server) =
        spawn_protocol_capturing_server("127.0.0.1:0", Arc::clone(&captured)).await;
    let (state_tx, _state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg(addr.port(), vec!["vt1".to_string()]),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let (ctx, _receiver) = make_ctx(CancellationToken::new());
    consumer
        .start(ctx)
        .await
        .expect("handshake must complete with subprotocol configured");

    assert_eq!(
        captured.lock().unwrap().as_deref(),
        Some("vt1"),
        "upgrade request must carry Sec-WebSocket-Protocol: vt1"
    );
    server.abort();
}

// --- Task 1.4: frame receive loop, mapping, backpressure, limits ---

/// Push-server variant: after the first connection completes its
/// handshake, sends `frames` (after an optional `delay` so tests can
/// arrange local state first), then holds the connection open until the
/// peer disconnects.
async fn spawn_frame_push_server(
    bind: &str,
    frames: Vec<Message>,
    delay: Duration,
) -> (SocketAddr, JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            let mut ws = match tokio_tungstenite::accept_async(stream).await {
                Ok(ws) => ws,
                Err(_) => return,
            };
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            for frame in frames {
                if ws.send(frame).await.is_err() {
                    return;
                }
            }
            while let Some(Ok(msg)) = ws.next().await {
                if msg.is_close() {
                    break;
                }
            }
        }
    });
    (addr, handle)
}

/// `make_ctx` variant that keeps the route-channel receiver (frame-loop
/// tests read the envelopes the consumer dispatches) and takes the route
/// id and channel capacity.
fn make_ctx_with_rx(
    token: CancellationToken,
    route_id: &str,
    capacity: usize,
) -> (ConsumerContext, mpsc::Receiver<ExchangeEnvelope>) {
    let (tx, rx) = mpsc::channel::<ExchangeEnvelope>(capacity);
    let (signal, _receiver) = StartupSignal::pair();
    let ctx = ConsumerContext::new(tx, token, route_id.into()).with_startup(signal);
    (ctx, rx)
}

/// Start a connected client consumer against `port` and hand back the
/// consumer plus its route-channel receiver.
async fn start_client_consumer(
    port: u16,
    runtime: Arc<dyn RuntimeObservability>,
    token: &CancellationToken,
    route_id: &str,
    capacity: usize,
    max_message_size: u32,
) -> (WsClientConsumer, mpsc::Receiver<ExchangeEnvelope>) {
    let (state_tx, _state_rx) = watch::channel(ClientConnState::Connecting);
    let mut cfg = client_cfg(port, Vec::new());
    cfg.inner.max_message_size = max_message_size;
    let mut consumer = WsClientConsumer::new(cfg, runtime, state_tx);
    let (ctx, rx) = make_ctx_with_rx(token.clone(), route_id, capacity);
    consumer.start(ctx).await.expect("start must succeed");
    (consumer, rx)
}

#[tokio::test]
async fn frames_become_exchanges() {
    let frames = vec![
        Message::text("f1"),
        Message::text("f2"),
        Message::text("f3"),
    ];
    let (addr, server) = spawn_frame_push_server("127.0.0.1:0", frames, Duration::ZERO).await;
    let token = CancellationToken::new();
    let (mut consumer, mut rx) = start_client_consumer(
        addr.port(),
        Arc::new(NoopRuntimeObservability),
        &token,
        "r1",
        16,
        65536,
    )
    .await;
    let handle = consumer.background_task_handle().expect("handle present");

    let mut bodies = Vec::new();
    for _ in 0..3 {
        let env = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("envelope within 2s")
            .expect("route channel open");
        assert!(
            env.reply_tx.is_none(),
            "client-consumer envelopes are fire-and-forget"
        );
        assert_eq!(
            env.exchange.input.header("CamelWsMessageType"),
            Some(&serde_json::Value::String("text".into())),
            "text frame must carry the text type header"
        );
        match &env.exchange.input.body {
            CamelBody::Text(s) => bodies.push(s.clone()),
            other => panic!("expected Text body, got {other:?}"),
        }
    }
    assert_eq!(bodies, vec!["f1", "f2", "f3"]);

    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), handle)
        .await
        .expect("task must exit within 1s of cancellation")
        .expect("no join error");
    result.expect("task must exit Ok");
    server.abort();
}

#[tokio::test]
async fn binary_frame_maps_to_bytes() {
    let frames = vec![Message::binary(vec![1u8, 2, 3])];
    let (addr, server) = spawn_frame_push_server("127.0.0.1:0", frames, Duration::ZERO).await;
    let token = CancellationToken::new();
    let (mut consumer, mut rx) = start_client_consumer(
        addr.port(),
        Arc::new(NoopRuntimeObservability),
        &token,
        "r1",
        16,
        65536,
    )
    .await;
    let handle = consumer.background_task_handle().expect("handle present");

    let env = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("envelope within 2s")
        .expect("route channel open");
    assert_eq!(
        env.exchange.input.header("CamelWsMessageType"),
        Some(&serde_json::Value::String("binary".into())),
        "binary frame must carry the binary type header"
    );
    match &env.exchange.input.body {
        CamelBody::Bytes(b) => assert_eq!(&b[..], &[1u8, 2, 3]),
        other => panic!("expected Bytes body, got {other:?}"),
    }

    token.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(1), handle).await;
    server.abort();
}

#[tokio::test]
async fn ping_pong_transparent() {
    let frames = vec![
        Message::Ping(vec![].into()),
        Message::Pong(vec![].into()),
        Message::text("only"),
    ];
    let (addr, server) = spawn_frame_push_server("127.0.0.1:0", frames, Duration::ZERO).await;
    let token = CancellationToken::new();
    let (mut consumer, mut rx) = start_client_consumer(
        addr.port(),
        Arc::new(NoopRuntimeObservability),
        &token,
        "r1",
        16,
        65536,
    )
    .await;
    let handle = consumer.background_task_handle().expect("handle present");

    let env = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("envelope within 2s")
        .expect("route channel open");
    match &env.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "only", "the single envelope is the text frame"),
        other => panic!("expected Text body, got {other:?}"),
    }

    // Exactly 1 envelope: after cancel the loop exits, dropping the last
    // sender, so recv must return None with no further envelope.
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), handle)
        .await
        .expect("task must exit within 1s")
        .expect("no join error");
    result.expect("task must exit Ok");
    assert!(
        rx.recv().await.is_none(),
        "ping/pong frames must not produce envelopes"
    );
    server.abort();
}

#[tokio::test]
async fn oversized_frame_dropped_flow_continues() {
    let frames = vec![Message::text("x".repeat(2048)), Message::text("0123456789")];
    let (addr, server) = spawn_frame_push_server("127.0.0.1:0", frames, Duration::ZERO).await;
    let token = CancellationToken::new();
    let metrics = Arc::new(RecordingMetrics::new());
    let runtime: Arc<dyn RuntimeObservability> = Arc::new(CountingRuntime {
        metrics: Arc::clone(&metrics),
    });
    let (mut consumer, mut rx) =
        start_client_consumer(addr.port(), runtime, &token, "r", 16, 1024).await;
    let handle = consumer.background_task_handle().expect("handle present");

    let env = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("envelope within 2s")
        .expect("route channel open");
    match &env.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "0123456789", "only the small frame flows"),
        other => panic!("expected Text body, got {other:?}"),
    }
    // The oversized frame produced no envelope: after cancel the channel
    // closes empty.
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), handle)
        .await
        .expect("task must exit within 1s")
        .expect("no join error");
    result.expect("task must exit Ok");
    assert!(rx.recv().await.is_none(), "no second envelope expected");

    assert_eq!(
        *metrics.errors.lock().unwrap(),
        vec![("r".to_string(), "e:ws:client-frame-drop".to_string())],
        "oversized drop must record exactly one error metric"
    );
    server.abort();
}

#[tokio::test]
async fn backpressure_pauses_reads() {
    let frames = vec![Message::text("aaa"), Message::text("bbb")];
    let (addr, server) = spawn_frame_push_server("127.0.0.1:0", frames, Duration::ZERO).await;
    let token = CancellationToken::new();
    // Capacity 1, receiver NOT drained: the second send must block.
    let (mut consumer, mut rx) = start_client_consumer(
        addr.port(),
        Arc::new(NoopRuntimeObservability),
        &token,
        "r1",
        1,
        65536,
    )
    .await;
    let handle = consumer.background_task_handle().expect("handle present");

    // Both socket writes complete into kernel buffers while the loop is
    // blocked delivering the first envelope into the full channel.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let env1 = rx.try_recv().expect("first envelope buffered");
    match &env1.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "aaa"),
        other => panic!("expected Text body, got {other:?}"),
    }
    match rx.try_recv() {
        Err(TryRecvError::Empty) => {}
        Ok(_) => panic!("loop must be blocked in send with a full channel"),
        Err(e) => panic!("unexpected try_recv error: {e}"),
    }

    // Drain: the blocked send completes and the second envelope arrives.
    let env2 = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("second envelope within 2s of draining")
        .expect("route channel open");
    match &env2.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "bbb", "reads resumed after drain"),
        other => panic!("expected Text body, got {other:?}"),
    }
    assert!(
        rx.try_recv().is_err(),
        "exactly two envelopes must have been dispatched"
    );

    token.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(1), handle).await;
    server.abort();
}

#[tokio::test]
async fn shutdown_while_backpressured() {
    let frames = vec![Message::text("aaa"), Message::text("bbb")];
    let (addr, server) = spawn_frame_push_server("127.0.0.1:0", frames, Duration::ZERO).await;
    let token = CancellationToken::new();
    let (mut consumer, _rx) = start_client_consumer(
        addr.port(),
        Arc::new(NoopRuntimeObservability),
        &token,
        "r1",
        1,
        65536,
    )
    .await;
    let handle = consumer.background_task_handle().expect("handle present");

    // Let the loop block in send on a full channel, then cancel: the
    // task must still exit Ok within 1s (cancel wins over the send).
    tokio::time::sleep(Duration::from_millis(200)).await;
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), handle)
        .await
        .expect("task must exit within 1s even while backpressured")
        .expect("no join error");
    result.expect("task must exit Ok on shutdown");
    server.abort();
}

#[tokio::test]
async fn frame_metrics_via_facade() {
    let frames = vec![Message::text("a"), Message::text("b")];
    let (addr, server) = spawn_frame_push_server("127.0.0.1:0", frames, Duration::ZERO).await;
    let token = CancellationToken::new();
    let metrics = Arc::new(RecordingMetrics::new());
    let runtime: Arc<dyn RuntimeObservability> = Arc::new(CountingRuntime {
        metrics: Arc::clone(&metrics),
    });
    let (mut consumer, mut rx) =
        start_client_consumer(addr.port(), runtime, &token, "r1", 16, 65536).await;
    let handle = consumer.background_task_handle().expect("handle present");

    for _ in 0..2 {
        tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("envelope within 2s")
            .expect("route channel open");
    }
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), handle)
        .await
        .expect("task must exit within 1s")
        .expect("no join error");
    result.expect("task must exit Ok");

    assert_eq!(
        *metrics.component_ops.lock().unwrap(),
        vec![
            ("ws".to_string(), "frame".to_string(), "success".to_string()),
            ("ws".to_string(), "frame".to_string(), "success".to_string()),
        ],
        "each delivered frame observes one ws/frame/success via the facade; \
         connect must emit no raw component operation"
    );
    server.abort();
}

#[tokio::test]
async fn dispatch_failure_emits_both() {
    // Delay the push so the receiver is provably gone before the frame
    // arrives and the send fails.
    let frames = vec![Message::text("doomed")];
    let (addr, server) =
        spawn_frame_push_server("127.0.0.1:0", frames, Duration::from_millis(300)).await;
    let token = CancellationToken::new();
    let metrics = Arc::new(RecordingMetrics::new());
    let runtime: Arc<dyn RuntimeObservability> = Arc::new(CountingRuntime {
        metrics: Arc::clone(&metrics),
    });
    let (mut consumer, rx) =
        start_client_consumer(addr.port(), runtime, &token, "r9", 16, 65536).await;
    let handle = consumer.background_task_handle().expect("handle present");
    drop(rx);

    let result = tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("task must exit after the send fails")
        .expect("no join error");
    let err = result.expect_err("dispatch failure must surface an error");
    assert!(
        matches!(err, camel_component_api::CamelError::ChannelClosed),
        "expected ChannelClosed, got: {err}"
    );

    assert_eq!(
        *metrics.component_ops.lock().unwrap(),
        vec![("ws".to_string(), "frame".to_string(), "failure".to_string())],
        "exactly one ws/frame/failure component operation"
    );
    assert_eq!(
        *metrics.errors.lock().unwrap(),
        vec![
            // The facade's failure emission (never lever-gated,
            // camel-api ComponentMetrics::observe) plus the loop's own
            // category-(b′) error-family entry.
            ("ws".to_string(), "e:ws:frame".to_string()),
            ("r9".to_string(), "b-prime:ws:client-dispatch".to_string()),
        ],
        "exactly one facade error emission and one dispatch-failure metric"
    );
    server.abort();
}

// --- Task 1.5: reconnect loop and exhaustion ---

/// Reconnect fixture: connection 1 is handshaked, pushed `first`, and held
/// open until `drop_gate` fires, then dropped abruptly (client-side EOF).
/// Connection 2's TCP connect is accepted but its HANDSHAKE is withheld
/// until `resume_gate` fires — no `Connected` can publish in between, so
/// the client's `Reconnecting` watch state is stable until the test
/// releases it.
async fn spawn_gated_reconnect_server(
    bind: &str,
    first: Message,
    second: Message,
    drop_gate: tokio::sync::oneshot::Receiver<()>,
    resume_gate: tokio::sync::oneshot::Receiver<()>,
) -> (SocketAddr, JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        // Connection 1: handshake, push one frame, hold until told to drop.
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = match tokio_tungstenite::accept_async(stream).await {
            Ok(ws) => ws,
            Err(_) => return,
        };
        if ws.send(first).await.is_err() {
            return;
        }
        if drop_gate.await.is_err() {
            return;
        }
        drop(ws); // abrupt EOF: forces the client's reconnect path
        // Connection 2: accept the TCP connect, withhold the handshake.
        let (stream, _) = listener.accept().await.unwrap();
        if resume_gate.await.is_err() {
            return;
        }
        let mut ws = match tokio_tungstenite::accept_async(stream).await {
            Ok(ws) => ws,
            Err(_) => return,
        };
        if ws.send(second).await.is_err() {
            return;
        }
        // Hold the second connection open until the peer goes away.
        while let Some(Ok(msg)) = ws.next().await {
            if msg.is_close() {
                break;
            }
        }
    });
    (addr, handle)
}

/// Server variant used for death-after-first-connection tests: accept one
/// connection, complete the handshake, hold it briefly so `start()` finishes,
/// then drop BOTH the connection and the listener — reconnect attempts must
/// find nothing listening.
async fn spawn_dying_ws_server(bind: &str) -> (u16, JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let ws = match tokio_tungstenite::accept_async(stream).await {
            Ok(ws) => ws,
            Err(_) => return,
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(ws);
        drop(listener);
    });
    (port, handle)
}

#[tokio::test]
async fn disconnect_reconnect_resumes_delivery() {
    let (drop_tx, drop_rx) = tokio::sync::oneshot::channel();
    let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
    let (addr, server) = spawn_gated_reconnect_server(
        "127.0.0.1:0",
        Message::text("one"),
        Message::text("two"),
        drop_rx,
        resume_rx,
    )
    .await;
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    let mut cfg = client_cfg(addr.port(), Vec::new());
    cfg.inner.reconnect_policy = NetworkRetryPolicy {
        enabled: true,
        max_attempts: 5,
        initial_delay: Duration::from_millis(20),
        ..NetworkRetryPolicy::default()
    };
    let mut consumer = WsClientConsumer::new(cfg, Arc::new(NoopRuntimeObservability), state_tx);
    let token = CancellationToken::new();
    let (ctx, mut rx) = make_ctx_with_rx(token.clone(), "r1", 16);
    consumer.start(ctx).await.expect("start must succeed");
    let handle = consumer.background_task_handle().expect("handle present");

    // First delivery on connection 1.
    let env1 = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("first envelope within 2s")
        .expect("route channel open");
    match &env1.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "one"),
        other => panic!("expected Text body, got {other:?}"),
    }

    // Force the drop; the client must observe EOF, publish Reconnecting,
    // and park in its (gated) reconnect attempt.
    drop_tx.send(()).expect("server task alive");
    tokio::time::timeout(Duration::from_secs(2), async {
        while *state_rx.borrow_and_update() != ClientConnState::Reconnecting {
            state_rx.changed().await.expect("conn_state_tx alive");
        }
    })
    .await
    .expect("Reconnecting must be observed after the drop");

    // Release the withheld handshake: the reconnect attempt succeeds.
    resume_tx.send(()).expect("server task alive");
    tokio::time::timeout(Duration::from_secs(2), async {
        while *state_rx.borrow_and_update() != ClientConnState::Connected {
            state_rx.changed().await.expect("conn_state_tx alive");
        }
    })
    .await
    .expect("Connected must be observed after reconnect");

    // Second delivery resumes on connection 2.
    let env2 = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("second envelope within 2s")
        .expect("route channel open");
    match &env2.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "two", "delivery resumed after reconnect"),
        other => panic!("expected Text body, got {other:?}"),
    }
    assert!(
        rx.try_recv().is_err(),
        "exactly two envelopes must have been dispatched"
    );

    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), handle)
        .await
        .expect("task must exit within 1s of cancellation")
        .expect("no join error");
    result.expect("task must exit Ok on shutdown");
    server.abort();
}

#[tokio::test]
async fn reconnect_exhaustion_returns_err() {
    let (port, server) = spawn_dying_ws_server("127.0.0.1:0").await;
    let (state_tx, state_rx) = watch::channel(ClientConnState::Connecting);
    // client_cfg policy: max_attempts=2, initial_delay=10ms.
    let mut consumer = WsClientConsumer::new(
        client_cfg(port, Vec::new()),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let token = CancellationToken::new();
    let (ctx, _rx) = make_ctx_with_rx(token.clone(), "r1", 16);
    consumer
        .start(ctx)
        .await
        .expect("initial connect must succeed");
    let handle = consumer.background_task_handle().expect("handle present");

    let result = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("task must terminate after reconnect exhaustion")
        .expect("no join error");
    let err = result.expect_err("reconnect exhaustion must surface an error");
    assert!(
        err.to_string().contains("exhausted"),
        "expected the exhaustion error, got: {err}"
    );
    assert_eq!(
        *state_rx.borrow(),
        ClientConnState::Exhausted,
        "watch must end Exhausted"
    );
    server.abort();
}

#[tokio::test]
async fn shutdown_during_reconnect_backoff() {
    let (port, server) = spawn_dying_ws_server("127.0.0.1:0").await;
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    let mut cfg = client_cfg(port, Vec::new());
    cfg.inner.reconnect_policy.initial_delay = Duration::from_secs(5);
    let mut consumer = WsClientConsumer::new(cfg, Arc::new(NoopRuntimeObservability), state_tx);
    let token = CancellationToken::new();
    let (ctx, _rx) = make_ctx_with_rx(token.clone(), "r1", 16);
    consumer
        .start(ctx)
        .await
        .expect("initial connect must succeed");
    let handle = consumer.background_task_handle().expect("handle present");

    // Deterministic: the reconnect sequence has begun (it cannot complete —
    // nothing is listening and the backoff is 5s).
    tokio::time::timeout(Duration::from_secs(2), async {
        while *state_rx.borrow_and_update() != ClientConnState::Reconnecting {
            state_rx.changed().await.expect("conn_state_tx alive");
        }
    })
    .await
    .expect("Reconnecting must be observed after the drop");

    token.cancel();
    let result = tokio::time::timeout(Duration::from_millis(500), handle)
        .await
        .expect("cancel must preempt the 5s backoff (exit within 500ms)")
        .expect("no join error");
    result.expect("task must exit Ok on shutdown during reconnect");
    server.abort();
}

#[tokio::test]
async fn exhaustion_error_recorded_once() {
    let port = unreachable_port();
    let metrics = Arc::new(RecordingMetrics::new());
    let runtime: Arc<dyn RuntimeObservability> = Arc::new(CountingRuntime {
        metrics: Arc::clone(&metrics),
    });
    let (state_tx, state_rx) = watch::channel(ClientConnState::Connecting);
    let mut cfg = client_cfg(port, Vec::new());
    cfg.inner.reconnect_policy.max_attempts = 3;
    let mut consumer = WsClientConsumer::new(cfg, runtime, state_tx);
    let (ctx, _receiver) = make_ctx(CancellationToken::new());
    let _err = consumer
        .start(ctx)
        .await
        .expect_err("unreachable start must fail");

    assert_eq!(
        metrics.attempts.lock().unwrap().len(),
        3,
        "exactly three connect attempts must be recorded"
    );
    assert_eq!(
        *metrics.errors.lock().unwrap(),
        vec![("connect".to_string(), "e:ws:connect".to_string())],
        "exactly one connect-exhaustion error must be recorded"
    );
    assert!(
        metrics.component_ops.lock().unwrap().is_empty(),
        "connect must emit no raw record_component_operation calls"
    );
    assert_eq!(*state_rx.borrow(), ClientConnState::Exhausted);
}

// --- Task 1.7: TLS (wss) client consumer ---

/// Absolute path of a committed TLS test fixture (generated once with
/// openssl at development time, see `tests/fixtures/`).
fn tls_fixture_path(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Client TLS config whose root store contains ONLY the fixture CA, built
/// on the shared seam's provider (ADR-0106 §6: immune to
/// provider-feature unification in the workspace).
fn fixture_client_config() -> rustls::ClientConfig {
    let ca_pem = std::fs::read(tls_fixture_path("ws-test-ca.crt"))
        .expect("fixture CA cert must be readable");
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls_pemfile::certs(&mut &ca_pem[..]) {
        roots
            .add(cert.expect("fixture CA must parse as a certificate"))
            .expect("fixture CA must be accepted as a root");
    }
    rustls::ClientConfig::builder_with_provider(
        camel_component_api::tls_provider::crypto_provider(),
    )
    .with_safe_default_protocol_versions()
    .expect("default protocol versions must be supported")
    .with_root_certificates(roots)
    .with_no_client_auth()
}

/// Server TLS config loaded from the committed fixture cert/key via
/// `rustls-pemfile`.
fn fixture_server_config() -> rustls::ServerConfig {
    let cert_pem = std::fs::read(tls_fixture_path("ws-test-server.crt"))
        .expect("fixture server cert must be readable");
    let key_pem = std::fs::read(tls_fixture_path("ws-test-server.key"))
        .expect("fixture server key must be readable");
    let certs: Vec<_> = rustls_pemfile::certs(&mut &cert_pem[..])
        .map(|c| c.expect("fixture server cert must parse"))
        .collect();
    let key = rustls_pemfile::private_key(&mut &key_pem[..])
        .expect("fixture server key must parse")
        .expect("fixture server key must be present");
    rustls::ServerConfig::builder_with_provider(
        camel_component_api::tls_provider::crypto_provider(),
    )
    .with_safe_default_protocol_versions()
    .expect("default protocol versions must be supported")
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .expect("fixture server cert+key must form a valid chain")
}

/// rustls-terminating push server: TLS-accepts ONE connection, upgrades it
/// to WebSocket, pushes `frames`, then holds the connection until the peer
/// disconnects.
async fn spawn_tls_push_server(bind: &str, frames: Vec<Message>) -> (SocketAddr, JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(fixture_server_config()));
    let handle = tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            let tls = match acceptor.accept(stream).await {
                Ok(tls) => tls,
                Err(_) => return,
            };
            let mut ws = match tokio_tungstenite::accept_async(tls).await {
                Ok(ws) => ws,
                Err(_) => return,
            };
            for frame in frames {
                if ws.send(frame).await.is_err() {
                    return;
                }
            }
            while let Some(Ok(msg)) = ws.next().await {
                if msg.is_close() {
                    break;
                }
            }
        }
    });
    (addr, handle)
}

#[tokio::test]
async fn wss_client_consumer_frames_flow() {
    let frames = vec![Message::text("tls-hello")];
    let (addr, server) = spawn_tls_push_server("127.0.0.1:0", frames).await;
    let cfg = WsEndpointConfig {
        scheme: "wss".into(),
        host: "localhost".into(),
        port: addr.port(),
        path: "/feed".into(),
        connect_timeout: Duration::from_secs(2),
        reconnect_policy: NetworkRetryPolicy {
            enabled: true,
            max_attempts: 2,
            initial_delay: Duration::from_millis(10),
            ..NetworkRetryPolicy::default()
        },
        ..WsEndpointConfig::default()
    }
    .client_config();
    let (state_tx, _state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(cfg, Arc::new(NoopRuntimeObservability), state_tx)
        .with_connector(tokio_tungstenite::Connector::Rustls(Arc::new(
            fixture_client_config(),
        )));
    let token = CancellationToken::new();
    let (ctx, mut rx) = make_ctx_with_rx(token.clone(), "r1", 16);
    consumer.start(ctx).await.expect("wss start must succeed");

    let env = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("envelope within 2s")
        .expect("route channel open");
    assert_eq!(
        env.exchange.input.header("CamelWsMessageType"),
        Some(&serde_json::Value::String("text".into())),
        "TLS server text frame must carry the text type header"
    );
    match &env.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "tls-hello", "TLS server frame must flow"),
        other => panic!("expected Text body, got {other:?}"),
    }

    token.cancel();
    server.abort();
}

/// rc-nftni (drainclaim): frame dispatch through the raw-sender path mints
/// a claim at the frame's acceptance dequeue and carries it on the
/// envelope. Exact totals: 1 while held, 0 after release. No wall-clock
/// sleeps — the recv is the barrier.
#[tokio::test]
async fn frame_dispatch_carries_in_flight_claim() {
    let frames = vec![Message::text("claim-me")];
    let (addr, server) = spawn_frame_push_server("127.0.0.1:0", frames, Duration::ZERO).await;

    let (state_tx, _state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg(addr.port(), Vec::new()),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );

    let counter = Arc::new(camel_api::InFlightGauge::new());
    let (tx, mut rx) = mpsc::channel::<ExchangeEnvelope>(16);
    let (signal, _startup_rx) = StartupSignal::pair();
    let ctx = ConsumerContext::new(tx, CancellationToken::new(), "claim-route".into())
        .with_startup(signal)
        .with_in_flight_counter(Arc::clone(&counter));

    consumer.start(ctx).await.expect("start must succeed");

    let mut env = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("envelope within 2s")
        .expect("route channel open");
    let claim = env
        .in_flight_claim
        .take()
        .expect("frame dispatch must carry an acceptance-minted claim");
    assert_eq!(
        counter.total(),
        1,
        "exact total: the acceptance mint is the only live claim"
    );
    drop(claim);
    drop(env);
    assert_eq!(
        counter.total(),
        0,
        "release exactly once when the holder drops"
    );

    consumer.stop().await.expect("stop must succeed");
    server.abort();
}

// --- ws-client-liveness Task 1.2: idle deadline, SessionEnd, log split ---

/// Paused-clock step helper (task-header protocol): a mock-timer sleep
/// that moves the clock and lets both peers settle. It is NOT an
/// I/O-completion guarantee — transient watch publications are observed
/// through the gated handshakes below, never by hoping a snapshot lands
/// in a window. Kept out of test bodies so `cargo xtask lint-test-sleep`
/// sees no test-body sleep.
async fn step(d: Duration) {
    tokio::time::sleep(d).await;
}

/// Gated silent peer: connection 1 handshakes immediately; every later
/// (reconnect) handshake blocks until the test grants one permit. While
/// connected the server never reads and never sends, so the half-open
/// silence is exact and tungstenite cannot auto-Pong anything back
/// (design.md §Plan-authoring constraints 1).
struct SilentServer {
    addr: SocketAddr,
    handle: JoinHandle<()>,
    /// One `send(())` releases exactly one reconnect handshake.
    permits: mpsc::UnboundedSender<()>,
    /// One `send(())` closes the CURRENT connection politely with
    /// `Message::Close` — never a bare drop, which tungstenite maps to
    /// `ResetWithoutClosingHandshake` (a stream error, not an ordinary
    /// close).
    close: mpsc::UnboundedSender<()>,
    /// Gated close acks: one `sender` per `send_close_on_command`, resolved
    /// after the server task sends the Close and observes the client's
    /// reaction (Close echo or EOF) under a bounded real-time wait.
    close_acks: mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>,
}

impl SilentServer {
    fn release_handshake(&self) {
        self.permits
            .send(())
            .expect("silent server task must stay alive");
    }

    /// Request a polite Close on the current connection and return the ack
    /// that resolves once the client reacts to it (Close echo or EOF) under
    /// a bounded real-time wait; write-ack fallback per design.md row 4.
    /// The caller brackets the await of the returned receiver with
    /// `tokio::time::resume()` (never await it while the clock is paused).
    fn send_close_on_command(&self) -> tokio::sync::oneshot::Receiver<()> {
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        self.close
            .send(())
            .expect("silent server task must stay alive");
        self.close_acks
            .send(ack_tx)
            .expect("silent server task must stay alive");
        ack_rx
    }
}

/// Accept any number of connections, handshake, then park without
/// reading or sending. Reconnect handshakes are gated one permit each.
/// The CURRENT connection stays parked while the next one is accepted —
/// the client abandons the old socket itself on idle expiry, so the
/// server must not wait for it to go away before accepting a reconnect.
async fn spawn_silent_server(bind: &str) -> SilentServer {
    spawn_silent_server_with(bind, None).await
}

async fn spawn_silent_server_with(bind: &str, frame: Option<Message>) -> SilentServer {
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (permits_tx, mut permits_rx) = mpsc::unbounded_channel::<()>();
    let (close_tx, mut close_rx) = mpsc::unbounded_channel::<()>();
    let (close_acks_tx, mut close_acks_rx) =
        mpsc::unbounded_channel::<tokio::sync::oneshot::Sender<()>>();
    let handle = tokio::spawn(async move {
        let mut first = true;
        let mut current: Option<tokio_tungstenite::WebSocketStream<_>> = None;
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = match accepted {
                        Ok(conn) => conn,
                        Err(_) => return,
                    };
                    if first {
                        first = false;
                    } else if permits_rx.recv().await.is_none() {
                        return;
                    }
                    let mut ws = match tokio_tungstenite::accept_async(stream).await {
                        Ok(ws) => ws,
                        Err(_) => continue,
                    };
                    if let Some(frame) = &frame {
                        match ws.send(frame.clone()).await {
                            Ok(()) => {}
                            Err(_) => return,
                        }
                    }
                    // Replacing the previous connection drops it; the
                    // client already abandoned that socket.
                    current = Some(ws);
                }
                cmd = close_rx.recv() => match cmd {
                    Some(()) => {
                        // 1:1 pairing with `send_close_on_command`: pull the
                        // ack FIRST. If `current` is `None`, the sender is
                        // dropped on scope exit so the waiter fails loudly
                        // instead of hanging.
                        let ack = close_acks_rx.recv().await;
                        // Polite close of the CURRENT connection: tungstenite
                        // maps a bare drop to a stream error, not an ordinary
                        // close, so the frame must be sent.
                        if let Some(mut ws) = current.take() {
                            let _ = ws.send(Message::Close(None)).await;
                            // Bounded real-time wait for the CLIENT'S REACTION
                            // (its Close echo or EOF). The result is
                            // intentionally ignored: the write-ack fallback
                            // still resolves the ack on timeout (design.md
                            // row 4). The bound MUST sit strictly below the
                            // test client's 500ms connect_timeout with
                            // handshake slack: otherwise this wait blocks
                            // accept() past the client's reconnect deadline
                            // and burns the single handshake permit on the
                            // stale attempt.
                            let _ = tokio::time::timeout(
                                std::time::Duration::from_millis(200),
                                async {
                                    loop {
                                        match ws.next().await {
                                            Some(Ok(Message::Close(_))) | None => break,
                                            Some(Ok(_)) => {}
                                            Some(Err(_)) => break,
                                        }
                                    }
                                },
                            )
                            .await;
                        }
                        if let Some(ack) = ack {
                            let _ = ack.send(());
                        }
                    }
                    None => return,
                },
            }
        }
    });
    SilentServer {
        addr,
        handle,
        permits: permits_tx,
        close: close_tx,
        close_acks: close_acks_tx,
    }
}

/// Variant that pushes `frame` on every connection after the handshake,
/// then parks without reading. Reconnect handshakes stay gated.
async fn spawn_silent_after_frame_server(bind: &str, frame: Message) -> SilentServer {
    spawn_silent_server_with(bind, Some(frame)).await
}

/// Recording peer: accepts any number of connections, records every
/// message RECEIVED from the client (kind, in order), keeps reading, and
/// pushes frames only through gated deliveries.
struct RecordingServer {
    addr: SocketAddr,
    handle: JoinHandle<()>,
    /// Every message RECEIVED from the client (kind, in order); the
    /// heartbeat tests read the Ping count from it.
    records: Arc<Mutex<Vec<&'static str>>>,
    /// Gated deliveries: the ack resolves after the server task fully wrote
    /// the frame.
    delivery_tx: mpsc::UnboundedSender<(Message, tokio::sync::oneshot::Sender<()>)>,
}

impl RecordingServer {
    /// Queue `frame` for the server task and await its write-completion ack.
    ///
    /// CONTRACT (design.md §deliver contract): NEVER await this while the
    /// tokio clock is paused — a parked await lets virtual time auto-advance
    /// straight to the idle/heartbeat timer. Callers bracket the await with
    /// `tokio::time::resume()` and a bounded real-time `tokio::time::timeout`.
    async fn deliver(&self, frame: Message) {
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        self.delivery_tx
            .send((frame, ack_tx))
            .expect("recording server task must stay alive");
        ack_rx
            .await
            .expect("delivery ack: recording server task must stay alive");
    }
}

async fn spawn_recording_server(bind: &str) -> RecordingServer {
    spawn_recording_server_with(bind, false).await
}

/// Opt-in variant for tests whose assertions depend on the peer reading a
/// just-sent frame without delay: disables Nagle (and with it the delayed-ACK
/// stall) on the accepted socket BEFORE the handshake, so the gated sequence
/// observes acceptance, not socket buffering.
async fn spawn_recording_server_nodelay(bind: &str) -> RecordingServer {
    spawn_recording_server_with(bind, true).await
}

async fn spawn_recording_server_with(bind: &str, nodelay: bool) -> RecordingServer {
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let records = Arc::new(Mutex::new(Vec::new()));
    let records_task = Arc::clone(&records);
    let (delivery_tx, mut delivery_rx) =
        mpsc::unbounded_channel::<(Message, tokio::sync::oneshot::Sender<()>)>();
    let handle = tokio::spawn(async move {
        let mut current: Option<tokio_tungstenite::WebSocketStream<_>> = None;
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = match accepted {
                        Ok(conn) => conn,
                        Err(_) => return,
                    };
                    // Opt-in: disable Nagle before the handshake so a gated
                    // frame write is readable by the peer without a delayed
                    // ACK stall. Default behaviour (false) is untouched.
                    if nodelay && stream.set_nodelay(true).is_err() {
                        continue;
                    }
                    // Handshake the new connection; replacing `current`
                    // releases the client's abandoned socket.
                    let ws = match tokio_tungstenite::accept_async(stream).await {
                        Ok(ws) => ws,
                        Err(_) => continue,
                    };
                    current = Some(ws);
                }
                incoming = async {
                    match current.as_mut() {
                        Some(ws) => ws.next().await,
                        None => std::future::pending().await,
                    }
                } => match incoming {
                    Some(Ok(msg)) => {
                        let kind = match &msg {
                            Message::Text(_) => "text",
                            Message::Binary(_) => "binary",
                            Message::Ping(_) => "ping",
                            Message::Pong(_) => "pong",
                            Message::Close(_) => "close",
                            Message::Frame(_) => "frame",
                        };
                        records_task.lock().unwrap().push(kind);
                        if msg.is_close() {
                            current = None;
                        }
                    }
                    _ => current = None,
                },
                gated = delivery_rx.recv() => match gated {
                    Some((frame, ack)) => {
                        if let Some(ws) = current.as_mut() {
                            match ws.send(frame).await {
                                Ok(()) => {
                                    let _ = ack.send(());
                                }
                                Err(_) => {
                                    current = None;
                                }
                            }
                        }
                    }
                    None => return,
                },
            }
        }
    });
    RecordingServer {
        addr,
        handle,
        records,
        delivery_tx,
    }
}

/// The `client_cfg` shape (client_consumer_tests.rs:205) plus the two
/// liveness knobs set directly (parse-time validation is bypassed by
/// construction, which is the point: the frame loop is under test).
fn client_cfg_liveness(port: u16, heartbeat: Duration, idle: Duration) -> WsClientConfig {
    let mut cfg = client_cfg(port, Vec::new());
    cfg.inner.heartbeat_interval = heartbeat;
    cfg.inner.idle_timeout = idle;
    cfg
}

/// Canonical guard from `docs/testing/tracing-capture-guards.md`: a bare
/// registry as process-global default heals/prevents callsite-interest
/// poisoning; never `unwrap` the first-wins result.
fn ensure_global_tracing_default() {
    static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if INIT.set(()).is_ok() {
        let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
    }
}

/// One captured event: level plus every recorded field (the `message`
/// field included, since `Event::record` visits it too).
struct CapturedEvent {
    level: tracing::Level,
    fields: String,
}

struct CollectingLayer {
    events: Arc<Mutex<Vec<CapturedEvent>>>,
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CollectingLayer {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = String::new();
        event.record(&mut CollectingVisitor {
            fields: &mut fields,
        });
        if let Ok(mut events) = self.events.lock() {
            events.push(CapturedEvent {
                level: *event.metadata().level(),
                fields,
            });
        }
    }
}

struct CollectingVisitor<'a> {
    fields: &'a mut String,
}

impl CollectingVisitor<'_> {
    fn record_field(&mut self, name: &str, value: &str) {
        use std::fmt::Write as _;
        write!(self.fields, " {name}={value}").ok();
    }
}

impl tracing::field::Visit for CollectingVisitor<'_> {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.record_field(field.name(), value);
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.record_field(field.name(), &format!("{value:?}"));
    }
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.record_field(field.name(), &value.to_string());
    }
}

/// Install the thread-local capture. The guard must stay alive across
/// every `step`: the events come from the spawned frame-loop task, which
/// runs on this same (current-thread) runtime — never use a
/// `multi_thread` flavor here.
fn install_capture() -> (
    Arc<Mutex<Vec<CapturedEvent>>>,
    tracing::subscriber::DefaultGuard,
) {
    use tracing_subscriber::layer::SubscriberExt as _;
    ensure_global_tracing_default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::registry().with(CollectingLayer {
        events: Arc::clone(&events),
    });
    let guard = tracing::subscriber::set_default(subscriber);
    (events, guard)
}

#[tokio::test]
async fn idle_expiry_reconnects_from_connect_silence() {
    let server = spawn_silent_server("127.0.0.1:0").await;
    let metrics = Arc::new(RecordingMetrics::new());
    let runtime: Arc<dyn RuntimeObservability> = Arc::new(CountingRuntime {
        metrics: Arc::clone(&metrics),
    });
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg_liveness(server.addr.port(), Duration::ZERO, Duration::from_secs(3)),
        runtime,
        state_tx,
    );
    let token = CancellationToken::new();
    let (ctx, _rx) = make_ctx_with_rx(token.clone(), "r1", 16);
    consumer.start(ctx).await.expect("start must succeed");
    assert_eq!(*state_rx.borrow_and_update(), ClientConnState::Connected);
    tokio::time::pause();

    // 3s mark = step 30; timers round up, so accept 30..=32 (3.0–3.2s).
    let mut first_reconnecting_step = None;
    for i in 1..=40u32 {
        step(Duration::from_millis(100)).await;
        if *state_rx.borrow_and_update() == ClientConnState::Reconnecting {
            first_reconnecting_step = Some(i);
            break;
        }
    }
    let seen = first_reconnecting_step.expect("idle expiry must publish Reconnecting within 4s");
    assert!(
        (30..=32).contains(&seen),
        "Reconnecting first seen at step {seen}, expected 30..=32 (3.0–3.2s)"
    );

    // Release the withheld reconnect handshake well inside the 500ms
    // connect timeout, then wait (no further steps) for Connected.
    tokio::time::resume();
    server.release_handshake();
    tokio::time::timeout(Duration::from_secs(5), async {
        while *state_rx.borrow_and_update() != ClientConnState::Connected {
            state_rx.changed().await.expect("conn_state_tx alive");
        }
    })
    .await
    .expect("Connected must return after the gated reconnect handshake");

    assert_eq!(
        metrics.attempts.lock().unwrap().len(),
        2,
        "initial connect + exactly ONE reconnect attempt (no stacked sequences)"
    );

    token.cancel();
    server.handle.abort();
}

#[tokio::test]
async fn idle_fires_at_mark_despite_own_pings() {
    let server = spawn_silent_after_frame_server("127.0.0.1:0", Message::text("hello")).await;
    let metrics = Arc::new(RecordingMetrics::new());
    let runtime: Arc<dyn RuntimeObservability> = Arc::new(CountingRuntime {
        metrics: Arc::clone(&metrics),
    });
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    // heartbeat 1s / idle 3s: the 1.3 tick arm sends Pings at 1s here, and
    // the 3.0–3.2s expiry window proves they do not extend the idle anchor.
    let mut consumer = WsClientConsumer::new(
        client_cfg_liveness(
            server.addr.port(),
            Duration::from_secs(1),
            Duration::from_secs(3),
        ),
        runtime,
        state_tx,
    );
    let token = CancellationToken::new();
    let (ctx, mut rx) = make_ctx_with_rx(token.clone(), "r1", 16);
    consumer.start(ctx).await.expect("start must succeed");
    // Gated consumption (design.md row 1): drain the inbound "hello" on
    // the real clock BEFORE pausing, so its idle-anchor reset lands at
    // virtual ~0 and the 3.0–3.2s expiry window is exact.
    let _hello = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("the server hello frame must be consumed before pause")
        .expect("route channel open");
    tokio::time::pause();
    let t0 = tokio::time::Instant::now();
    assert_eq!(*state_rx.borrow_and_update(), ClientConnState::Connected);

    for _ in 0..29 {
        step(Duration::from_millis(100)).await;
    }
    assert_eq!(
        *state_rx.borrow_and_update(),
        ClientConnState::Connected,
        "2.9s of silence is still inside the 3s idle window"
    );

    let mut first_seen = None;
    for _ in 0..4 {
        step(Duration::from_millis(100)).await;
        let elapsed = tokio::time::Instant::now() - t0;
        if *state_rx.borrow_and_update() == ClientConnState::Reconnecting {
            first_seen = Some(elapsed);
            break;
        }
        assert!(
            elapsed <= Duration::from_millis(3200),
            "idle must fire by 3.2s of silence; elapsed {elapsed:?}"
        );
    }
    let elapsed = first_seen.expect("idle must fire by 3.2s of silence");
    assert!(
        elapsed >= Duration::from_secs(3),
        "idle must not fire before the 3s mark; got {elapsed:?}"
    );
    assert!(
        elapsed <= Duration::from_millis(3200),
        "idle must fire by 3.2s; got {elapsed:?}"
    );

    tokio::time::resume();
    server.release_handshake();
    tokio::time::timeout(Duration::from_secs(5), async {
        while *state_rx.borrow_and_update() != ClientConnState::Connected {
            state_rx.changed().await.expect("conn_state_tx alive");
        }
    })
    .await
    .expect("Connected must return after the gated reconnect handshake");

    assert_eq!(
        metrics.attempts.lock().unwrap().len(),
        2,
        "initial connect + exactly ONE reconnect attempt"
    );

    token.cancel();
    server.handle.abort();
}

#[tokio::test]
async fn control_frames_reset_idle_no_reconnect_no_exchanges() {
    // One kind per phase (rather than the plan's alternating cadence):
    // under a paused clock a pending tungstenite read is not reliably
    // woken by a Ping that follows a server Pong (a lost readiness edge,
    // reproduced in a plain loopback client without this consumer), so a
    // mixed sequence stalls the read. Separate per-kind phases still pin
    // the requirement: if a control kind does not reset the activity
    // clock, the 3s window at a 2s cadence fires from the session seed and
    // the watch changes. The recording peer's reads are harmless here:
    // the client sends no Pings (heartbeat 0) and no data, so no
    // tungstenite auto-Pong can reset the anchor.
    for kind in ["ping", "pong"] {
        let server = spawn_recording_server_nodelay("127.0.0.1:0").await;
        let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
        let mut consumer = WsClientConsumer::new(
            client_cfg_liveness(server.addr.port(), Duration::ZERO, Duration::from_secs(3)),
            Arc::new(NoopRuntimeObservability),
            state_tx,
        );
        let token = CancellationToken::new();
        let (ctx, mut rx) = make_ctx_with_rx(token.clone(), "r1", 16);
        consumer.start(ctx).await.expect("start must succeed");
        assert_eq!(*state_rx.borrow_and_update(), ClientConnState::Connected);
        tokio::time::pause();

        for i in 0..10u32 {
            step(Duration::from_secs(2)).await;
            assert!(
                !state_rx.has_changed().unwrap(),
                "{kind} frames must reset the idle clock (step {i})"
            );
            assert_eq!(
                *state_rx.borrow_and_update(),
                ClientConnState::Connected,
                "{kind} frames must reset the idle clock (step {i})"
            );
            assert!(
                matches!(rx.try_recv(), Err(TryRecvError::Empty)),
                "control frames must never become exchanges ({kind}, step {i})"
            );
            let frame = if kind == "ping" {
                Message::Ping(Vec::new().into())
            } else {
                Message::Pong(Vec::new().into())
            };
            tokio::time::resume();
            tokio::time::timeout(Duration::from_secs(5), server.deliver(frame))
                .await
                .expect("gated control-frame delivery must complete on the real clock");
            tokio::time::pause();
        }

        token.cancel();
        server.handle.abort();
        tokio::time::resume();
    }
}

#[tokio::test]
async fn idle_window_pauses_during_pending_delivery() {
    let server = spawn_recording_server_nodelay("127.0.0.1:0").await;
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg_liveness(server.addr.port(), Duration::ZERO, Duration::from_secs(3)),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let token = CancellationToken::new();
    let (ctx, mut rx) = make_ctx_with_rx(token.clone(), "r1", 1);
    consumer.start(ctx).await.expect("start must succeed");
    assert_eq!(*state_rx.borrow_and_update(), ClientConnState::Connected);
    tokio::time::pause();

    // f1 fills the cap-1 channel; f2 is read and parked as the pending
    // delivery (do NOT drain yet).
    tokio::time::resume();
    tokio::time::timeout(Duration::from_secs(5), async {
        server.deliver(Message::text("f1")).await;
        server.deliver(Message::text("f2")).await;
    })
    .await
    .expect("gated delivery of f1 and f2 must complete on the real clock");
    tokio::time::pause();
    step(Duration::from_millis(500)).await;
    assert_eq!(
        rx.len(),
        1,
        "f1 fills the channel; f2 is parked as the pending delivery"
    );

    // Longer than the 3s idle window with the channel still full: the
    // idle timer must not be armed while a delivery is pending.
    for _ in 0..4 {
        step(Duration::from_secs(1)).await;
        assert_eq!(
            *state_rx.borrow_and_update(),
            ClientConnState::Connected,
            "the idle window is paused while a delivery is pending"
        );
        assert_eq!(rx.len(), 1, "the pending delivery stays parked");
    }

    let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("f1 within 5s")
        .expect("route channel open");
    match &first.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "f1"),
        other => panic!("expected Text body, got {other:?}"),
    }
    let second = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("f2 within 5s")
        .expect("route channel open");
    match &second.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "f2", "the parked delivery completes in order"),
        other => panic!("expected Text body, got {other:?}"),
    }

    // The idle window restarted at the completed delivery: the 4s accrued
    // while parked must not fire it.
    step(Duration::from_millis(100)).await;
    assert_eq!(
        *state_rx.borrow_and_update(),
        ClientConnState::Connected,
        "the idle window restarts when the delivery completes"
    );

    tokio::time::resume();
    tokio::time::timeout(Duration::from_secs(5), server.deliver(Message::text("f3")))
        .await
        .expect("gated delivery of f3 must complete on the real clock");
    let third = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("f3 within 5s")
        .expect("route channel open");
    match &third.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "f3", "the connection is intact after the drain"),
        other => panic!("expected Text body, got {other:?}"),
    }

    token.cancel();
    server.handle.abort();
}

#[tokio::test]
async fn idle_expiry_logs_warn_with_interval_and_redacted_url() {
    // Capturing guard: the events come from the spawned frame-loop task
    // on this current-thread runtime; the guard stays alive across steps.
    let (events, _capture_guard) = install_capture();

    let server = spawn_silent_server("127.0.0.1:0").await;
    let port = server.addr.port();
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg_liveness(port, Duration::ZERO, Duration::from_secs(3)),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let (ctx, _rx) = make_ctx_with_rx(CancellationToken::new(), "r1", 16);
    consumer.start(ctx).await.expect("start must succeed");
    assert_eq!(*state_rx.borrow_and_update(), ClientConnState::Connected);
    tokio::time::pause();

    // Idle expiry: observe Reconnecting while the handshake is gated.
    let mut idle_expiry_step = None;
    for i in 1..=40u32 {
        step(Duration::from_millis(100)).await;
        if *state_rx.borrow_and_update() == ClientConnState::Reconnecting {
            idle_expiry_step = Some(i);
            break;
        }
    }
    assert!(
        idle_expiry_step.is_some(),
        "idle expiry must publish Reconnecting within 4s"
    );
    tokio::time::resume();
    server.release_handshake();
    tokio::time::timeout(Duration::from_secs(5), async {
        while *state_rx.borrow_and_update() != ClientConnState::Connected {
            state_rx.changed().await.expect("conn_state_tx alive");
        }
    })
    .await
    .expect("Connected must return after the idle-driven reconnect");

    // Ordinary-disconnect contrast: a POLITE server-initiated Close.
    let close_acked = server.send_close_on_command();
    tokio::time::timeout(Duration::from_secs(5), close_acked)
        .await
        .expect("the polite Close must be written on the real clock")
        .expect("close ack: the silent server must react on a live connection");
    tokio::time::pause();
    let mut close_reconnecting = false;
    for _ in 0..40u32 {
        step(Duration::from_millis(100)).await;
        if *state_rx.borrow_and_update() == ClientConnState::Reconnecting {
            close_reconnecting = true;
            break;
        }
    }
    assert!(
        close_reconnecting,
        "the polite Close must publish Reconnecting (ordinary disconnect path)"
    );
    tokio::time::resume();
    server.release_handshake();
    tokio::time::timeout(Duration::from_secs(5), async {
        while *state_rx.borrow_and_update() != ClientConnState::Connected {
            state_rx.changed().await.expect("conn_state_tx alive");
        }
    })
    .await
    .expect("Connected must return after the close-driven reconnect");

    consumer.stop().await.expect("stop must succeed");

    let captured = events.lock().unwrap();
    let url = format!("url=ws://127.0.0.1:{port}/");
    // The ws URL carries no credentials by construction (`WsEndpointConfig`
    // has no userinfo field), so this pins the redaction pass-through, not
    // the redaction itself.
    let idle_warns: Vec<_> = captured
        .iter()
        .filter(|e| {
            e.level == tracing::Level::WARN
                && e.fields.contains("WebSocket client consumer idle timeout")
        })
        .collect();
    assert_eq!(
        idle_warns.len(),
        1,
        "exactly one idle-timeout WARN, got {captured:?}",
        captured = captured
            .iter()
            .map(|e| format!("{:?}:{}", e.level, e.fields))
            .collect::<Vec<_>>()
    );
    assert!(
        idle_warns[0].fields.contains("idle=3s"),
        "the idle WARN must name the interval: {}",
        idle_warns[0].fields
    );
    assert!(
        idle_warns[0].fields.contains(&url),
        "the idle WARN must carry the redacted URL '{url}': {}",
        idle_warns[0].fields
    );
    assert!(
        !captured.iter().any(|e| e.level == tracing::Level::WARN
            && e.fields
                .contains("WebSocket client consumer disconnected; reconnecting")),
        "ordinary disconnects must stay INFO, never WARN"
    );
    let disconnect_infos: Vec<_> = captured
        .iter()
        .filter(|e| {
            e.level == tracing::Level::INFO
                && e.fields
                    .contains("WebSocket client consumer disconnected; reconnecting")
        })
        .collect();
    assert_eq!(
        disconnect_infos.len(),
        1,
        "exactly one ordinary-disconnect INFO for the polite Close"
    );
    assert!(
        disconnect_infos[0].fields.contains(&url),
        "the INFO disconnect must carry its url field: {}",
        disconnect_infos[0].fields
    );

    server.handle.abort();
}

#[tokio::test]
async fn defaults_zero_idle_arms_no_timeout() {
    let server = spawn_silent_server("127.0.0.1:0").await;
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg(server.addr.port(), Vec::new()),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let token = CancellationToken::new();
    let (ctx, _rx) = make_ctx_with_rx(token.clone(), "r1", 16);
    consumer.start(ctx).await.expect("start must succeed");
    assert_eq!(*state_rx.borrow_and_update(), ClientConnState::Connected);
    tokio::time::pause();

    for i in 0..10u32 {
        step(Duration::from_secs(1)).await;
        assert_eq!(
            *state_rx.borrow_and_update(),
            ClientConnState::Connected,
            "zero idle must arm no timeout (step {i})"
        );
    }

    token.cancel();
    server.handle.abort();
}

// --- ws-client-liveness Task 1.3: heartbeat Ping tick ---

/// Ping count the recording peer has received from the client so far —
/// the observable effect of the heartbeat tick arm.
fn ping_count(server: &RecordingServer) -> usize {
    server
        .records
        .lock()
        .unwrap()
        .iter()
        .filter(|kind| **kind == "ping")
        .count()
}

#[tokio::test]
async fn heartbeat_sends_ping_at_interval_and_keeps_reading() {
    let server = spawn_recording_server_nodelay("127.0.0.1:0").await;
    let token = CancellationToken::new();
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg_liveness(server.addr.port(), Duration::from_secs(1), Duration::ZERO),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let (ctx, mut rx) = make_ctx_with_rx(token.clone(), "r1", 16);
    consumer.start(ctx).await.expect("start must succeed");
    assert_eq!(*state_rx.borrow_and_update(), ClientConnState::Connected);
    tokio::time::pause();

    // Settle below the first interval mark: the ticker's immediate first
    // tick is the only Ping so far.
    step(Duration::from_millis(900)).await;
    assert_eq!(
        ping_count(&server),
        1,
        "the immediate first tick must send exactly one Ping"
    );

    // Cross the 1s interval mark: the interval re-fires.
    step(Duration::from_secs(1)).await;
    step(Duration::from_millis(100)).await;
    assert!(
        ping_count(&server) >= 2,
        "the interval must re-fire after the first tick; got {} Ping(s)",
        ping_count(&server)
    );

    // The loop keeps reading while it sends Pings.
    tokio::time::resume();
    tokio::time::timeout(
        Duration::from_secs(5),
        server.deliver(Message::text("after-ping")),
    )
    .await
    .expect("gated delivery of after-ping must complete on the real clock");
    let env = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("frame within 5s")
        .expect("route channel open");
    match &env.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "after-ping"),
        other => panic!("expected Text body, got {other:?}"),
    }

    token.cancel();
    server.handle.abort();
}

#[tokio::test]
async fn pending_delivery_skips_heartbeat_tick() {
    // Nagle is disabled server-side BEFORE the handshake: the assertions
    // below observe client ACCEPTANCE, never a delayed-ACK socket stall.
    let server = spawn_recording_server_nodelay("127.0.0.1:0").await;
    let token = CancellationToken::new();
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg_liveness(server.addr.port(), Duration::from_secs(1), Duration::ZERO),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let gauge = Arc::new(camel_api::InFlightGauge::new());
    let (tx, mut rx) = mpsc::channel::<ExchangeEnvelope>(1);
    let (signal, _startup_rx) = StartupSignal::pair();
    let ctx = ConsumerContext::new(tx, token.clone(), "r1".into())
        .with_startup(signal)
        .with_in_flight_counter(Arc::clone(&gauge));
    consumer.start(ctx).await.expect("start must succeed");
    assert_eq!(*state_rx.borrow_and_update(), ClientConnState::Connected);
    tokio::time::pause();

    // The first-tick Ping is sent and recorded.
    step(Duration::from_millis(500)).await;

    // t1 fills the cap-1 channel and t2 becomes the parked pending delivery.
    // Both writes are gated: the server task writes them back to back and each ack proves its write.
    tokio::time::resume();
    tokio::time::timeout(Duration::from_secs(5), async {
        server.deliver(Message::text("t1")).await;
        server.deliver(Message::text("t2")).await;
    })
    .await
    .expect("gated delivery of t1 and t2 must complete on the real clock");
    tokio::time::pause();
    // 0.9s total: still before the first interval mark.
    step(Duration::from_millis(400)).await;
    assert_eq!(
        rx.len(),
        1,
        "t1 fills the channel; t2 is the parked pending delivery"
    );
    // Two live claims prove BOTH frames were accepted off the socket: t1 is
    // still queued on the route channel, t2 is parked in the frame loop.
    assert_eq!(
        gauge.total(),
        2,
        "the second claim proves t2 was accepted, not merely socket-buffered"
    );
    let pings_before_park = ping_count(&server);

    // Cross two interval marks with the channel still full: the gated tick
    // arm must not fire while a delivery is pending. Assert BEFORE draining.
    for _ in 0..2 {
        step(Duration::from_secs(1)).await;
    }
    assert_eq!(rx.len(), 1, "the channel is still full while parked");
    assert_eq!(
        ping_count(&server),
        pings_before_park,
        "a pending delivery must skip the heartbeat tick"
    );
    assert_eq!(
        gauge.total(),
        2,
        "both claims stay live: no Ping interrupted the pending delivery"
    );

    // Drain: the parked delivery is not lost and completes in order.
    let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("t1 within 5s")
        .expect("route channel open");
    match &first.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "t1"),
        other => panic!("expected Text body, got {other:?}"),
    }
    let second = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("t2 within 5s")
        .expect("route channel open");
    match &second.exchange.input.body {
        CamelBody::Text(s) => assert_eq!(s, "t2", "the parked delivery completes in order"),
        other => panic!("expected Text body, got {other:?}"),
    }

    token.cancel();
    server.handle.abort();
}

#[tokio::test]
async fn defaults_zero_heartbeat_sends_no_ping() {
    let server = spawn_recording_server("127.0.0.1:0").await;
    let token = CancellationToken::new();
    let (state_tx, mut state_rx) = watch::channel(ClientConnState::Connecting);
    let mut consumer = WsClientConsumer::new(
        client_cfg_liveness(server.addr.port(), Duration::ZERO, Duration::ZERO),
        Arc::new(NoopRuntimeObservability),
        state_tx,
    );
    let (ctx, _rx) = make_ctx_with_rx(token.clone(), "r1", 16);
    consumer.start(ctx).await.expect("start must succeed");
    assert_eq!(*state_rx.borrow_and_update(), ClientConnState::Connected);
    tokio::time::pause();

    for _ in 0..5 {
        step(Duration::from_secs(1)).await;
    }

    // Snapshot BEFORE stopping the consumer: cancel sends a Close frame.
    assert!(
        server.records.lock().unwrap().is_empty(),
        "zero heartbeat must send nothing from the client"
    );

    token.cancel();
    server.handle.abort();
}
