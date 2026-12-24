//! Fake MQTT 3.1.1 broker harness for `camel-component-mqtt` tests.
//!
//! The broker speaks just enough of the protocol (CONNACK, SUBACK, QoS 1
//! PUBLISH, PUBACK) to drive the consumer task against a scripted wire trace.
//! Everything is bounded: readings and writes are wrapped in an inner timeout
//! so no spawned task can outlive the test's outer deadlines.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::BytesMut;
use rumqttc::QoS;
use rumqttc::mqttbytes::Error;
use rumqttc::mqttbytes::v4::{
    ConnAck, Connect, ConnectReturnCode, Packet, PubAck, Publish, SubAck, Subscribe,
    SubscribeReasonCode,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;

const MAX_PACKET_SIZE: usize = 262_144;
const INNER_TIMEOUT: Duration = Duration::from_secs(60);
const TEST_TIMEOUT: Duration = Duration::from_secs(10);
const TOPIC: &str = "drain/test";

// ─── Wire helpers ──────────────────────────────────────────────────────────

pub(crate) fn encode_connack() -> BytesMut {
    let mut buf = BytesMut::new();
    ConnAck::new(ConnectReturnCode::Success, false)
        .write(&mut buf)
        .expect("connack encode");
    buf
}

pub(crate) fn encode_suback(pkid: u16) -> BytesMut {
    let mut buf = BytesMut::new();
    SubAck::new(pkid, vec![SubscribeReasonCode::Success(QoS::AtLeastOnce)])
        .write(&mut buf)
        .expect("suback encode");
    buf
}

pub(crate) fn encode_publish_burst(topic: &str, pkids: RangeInclusive<u16>) -> BytesMut {
    let mut buf = BytesMut::new();
    for pkid in pkids {
        let mut publish = Publish::new(topic, QoS::AtLeastOnce, format!("m{pkid}"));
        publish.pkid = pkid;
        publish.write(&mut buf).expect("publish encode");
    }
    buf
}

fn encode_publish(topic: &str, pkid: u16) -> BytesMut {
    encode_publish_burst(topic, pkid..=pkid)
}

// ─── Fake broker ───────────────────────────────────────────────────────────

/// What the broker sends after answering a SUBSCRIBE.
pub(crate) enum AfterSubAck {
    /// Immediately send pkids `1..=n` as one contiguous burst.
    Burst(u16),
    /// Send only `first_two`, then send `then` once both are acknowledged.
    OneByOneAfterAcks { first_two: [u16; 2], then: u16 },
}

pub(crate) struct FakeMqttBroker {
    addr: SocketAddr,
    pubacks: Arc<Mutex<Vec<u16>>>,
    closed: Arc<AtomicBool>,
    listener: Arc<Mutex<Option<TcpListener>>>,
    health: Arc<Mutex<Option<Result<(), String>>>>,
}

impl FakeMqttBroker {
    pub(crate) async fn bind() -> Self {
        let listener = match timeout(INNER_TIMEOUT, TcpListener::bind(("127.0.0.1", 0))).await {
            Ok(Ok(listener)) => listener,
            Ok(Err(err)) => panic!("broker bind failed: {err}"),
            Err(_) => panic!("broker bind timed out"),
        };
        let addr = listener.local_addr().expect("broker local addr");
        Self {
            addr,
            pubacks: Arc::new(Mutex::new(Vec::new())),
            closed: Arc::new(AtomicBool::new(false)),
            listener: Arc::new(Mutex::new(Some(listener))),
            health: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub(crate) fn pubacks(&self) -> Vec<u16> {
        self.pubacks.lock().expect("pubacks lock").clone()
    }

    pub(crate) fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub(crate) fn health(&self) -> Option<Result<(), String>> {
        self.health.lock().expect("health lock").clone()
    }

    pub(crate) fn serve_handshake_then(
        &self,
        after_suback: AfterSubAck,
    ) -> JoinHandle<Result<(), String>> {
        let listener = self
            .listener
            .lock()
            .expect("listener lock")
            .take()
            .expect("listener already consumed by serve_handshake_then");
        let pubacks = Arc::clone(&self.pubacks);
        let closed = Arc::clone(&self.closed);
        let health = Arc::clone(&self.health);

        tokio::spawn(async move {
            let result = broker_script(listener, after_suback, pubacks).await;
            if result.is_ok() {
                closed.store(true, Ordering::SeqCst);
            }
            *health.lock().expect("health lock") = Some(result.clone());
            result
        })
    }
}

async fn write_bounded(stream: &mut TcpStream, buf: &[u8], label: &str) -> Result<(), String> {
    match timeout(INNER_TIMEOUT, stream.write_all(buf)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(format!("{label} write failed: {err}")),
        Err(_) => Err(format!("{label} write timed out")),
    }
}

async fn broker_script(
    listener: TcpListener,
    after_suback: AfterSubAck,
    pubacks: Arc<Mutex<Vec<u16>>>,
) -> Result<(), String> {
    let (mut stream, _peer) = match timeout(INNER_TIMEOUT, listener.accept()).await {
        Ok(Ok(accepted)) => accepted,
        Ok(Err(err)) => return Err(format!("broker accept failed: {err}")),
        Err(_) => return Err("broker accept timed out".to_string()),
    };

    let mut read_buf = BytesMut::with_capacity(4096);
    let mut then_sent = false;

    loop {
        loop {
            match Packet::read(&mut read_buf, MAX_PACKET_SIZE) {
                Ok(Packet::Connect(_)) => {
                    let response = encode_connack();
                    write_bounded(&mut stream, &response, "connack").await?;
                }
                Ok(Packet::Subscribe(subscribe)) => {
                    let mut response = encode_suback(subscribe.pkid);
                    match &after_suback {
                        AfterSubAck::Burst(count) => {
                            let burst = encode_publish_burst(TOPIC, 1..=*count);
                            response.extend_from_slice(&burst);
                        }
                        AfterSubAck::OneByOneAfterAcks { first_two, .. } => {
                            for pkid in first_two {
                                let publish = encode_publish(TOPIC, *pkid);
                                response.extend_from_slice(&publish);
                            }
                        }
                    }
                    // One contiguous buffer, one write_all, before reading
                    // any PUBACK.
                    write_bounded(&mut stream, &response, "suback+bootstrap publishes").await?;
                }
                Ok(Packet::PubAck(ack)) => {
                    let then_to_send = {
                        let mut observed = pubacks.lock().expect("pubacks lock");
                        observed.push(ack.pkid);
                        match &after_suback {
                            AfterSubAck::OneByOneAfterAcks { first_two, then }
                                if !then_sent
                                    && first_two.iter().all(|pkid| observed.contains(pkid)) =>
                            {
                                Some(*then)
                            }
                            _ => None,
                        }
                    };
                    if let Some(pkid) = then_to_send {
                        then_sent = true;
                        let publish = encode_publish(TOPIC, pkid);
                        write_bounded(&mut stream, &publish, "then publish").await?;
                    }
                }
                // Tests finish well inside the 60 s keep-alive.
                Ok(Packet::PingReq) | Ok(Packet::Disconnect) => {}
                Ok(_) => {}
                Err(Error::InsufficientBytes(_)) => break,
                Err(err) => return Err(format!("broker decode failed: {err}")),
            }
        }

        match timeout(INNER_TIMEOUT, stream.read_buf(&mut read_buf)).await {
            Ok(Ok(0)) => {
                if read_buf.is_empty() {
                    return Ok(());
                }
                return Err("eof with partial packet buffered".to_string());
            }
            Ok(Ok(_)) => {}
            Ok(Err(err)) => return Err(format!("broker socket read failed: {err}")),
            Err(_) => return Err("broker read timed out".to_string()),
        }
    }
}

// ─── Raw test client helpers ───────────────────────────────────────────────

#[derive(Default)]
struct ClientReadState {
    connack: bool,
    suback: bool,
    publishes: Vec<u16>,
}

fn encode_connect_and_subscribe(client_id: &str, topic: &str, pkid: u16) -> BytesMut {
    let mut buf = BytesMut::new();
    Connect::new(client_id)
        .write(&mut buf)
        .expect("connect encode");
    let mut subscribe = Subscribe::new(topic, QoS::AtLeastOnce);
    subscribe.pkid = pkid;
    subscribe.write(&mut buf).expect("subscribe encode");
    buf
}

fn encode_pubacks(pkids: &[u16]) -> BytesMut {
    let mut buf = BytesMut::new();
    for pkid in pkids {
        PubAck::new(*pkid).write(&mut buf).expect("puback encode");
    }
    buf
}

async fn connect_client(addr: SocketAddr) -> TcpStream {
    match timeout(TEST_TIMEOUT, TcpStream::connect(addr)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(err)) => panic!("client connect failed: {err}"),
        Err(_) => panic!("client connect timed out"),
    }
}

async fn write_client_packets(stream: &mut TcpStream, buf: &[u8], label: &str) {
    match timeout(TEST_TIMEOUT, stream.write_all(buf)).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => panic!("{label} write failed: {err}"),
        Err(_) => panic!("{label} write timed out"),
    }
}

fn drain_buffered(buf: &mut BytesMut, state: &mut ClientReadState) {
    loop {
        match Packet::read(buf, MAX_PACKET_SIZE) {
            Ok(Packet::ConnAck(_)) => state.connack = true,
            Ok(Packet::SubAck(_)) => state.suback = true,
            Ok(Packet::Publish(publish)) => state.publishes.push(publish.pkid),
            Ok(_) => {}
            Err(Error::InsufficientBytes(_)) => return,
            Err(err) => panic!("client decode failed: {err}"),
        }
    }
}

async fn poll_until(
    stream: &mut TcpStream,
    buf: &mut BytesMut,
    state: &mut ClientReadState,
    label: &str,
    mut done: impl FnMut(&ClientReadState) -> bool,
) {
    let poll = async {
        loop {
            drain_buffered(buf, state);
            if done(state) {
                break;
            }
            match stream.try_read_buf(buf) {
                Ok(0) => panic!("{label}: unexpected eof from broker"),
                Ok(_) => {}
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    tokio::task::yield_now().await;
                }
                Err(err) => panic!("{label}: client read failed: {err}"),
            }
        }
    };
    match timeout(TEST_TIMEOUT, poll).await {
        Ok(()) => {}
        Err(_) => panic!("{label}: timed out waiting for broker packets"),
    }
}

async fn join_bounded(handle: &mut JoinHandle<Result<(), String>>) -> Result<(), String> {
    match timeout(TEST_TIMEOUT, &mut *handle).await {
        Ok(Ok(result)) => result,
        Ok(Err(err)) => Err(format!("broker task join error: {err}")),
        Err(_) => {
            handle.abort();
            let _ = timeout(Duration::from_secs(5), &mut *handle).await;
            Err("broker task timed out".to_string())
        }
    }
}

// ─── Tests ─────────────────────────────────────────────────────────────────

#[test]
fn broker_packet_helpers_roundtrip() {
    let mut buf = encode_connack();
    buf.extend_from_slice(&encode_suback(1));
    buf.extend_from_slice(&encode_publish_burst(TOPIC, 1..=25));

    let mut packets = Vec::new();
    loop {
        match Packet::read(&mut buf, MAX_PACKET_SIZE) {
            Ok(packet) => packets.push(packet),
            Err(Error::InsufficientBytes(_)) => break,
            Err(err) => panic!("decode failed: {err}"),
        }
    }

    assert!(buf.is_empty(), "final buffer must be fully consumed");
    assert_eq!(packets.len(), 27, "ConnAck + SubAck + 25 publishes");

    assert!(
        matches!(packets[0], Packet::ConnAck(_)),
        "first packet is ConnAck"
    );
    match &packets[1] {
        Packet::SubAck(suback) => assert_eq!(suback.pkid, 1),
        _ => panic!("second packet must be SubAck"),
    }
    for (index, packet) in packets[2..].iter().enumerate() {
        match packet {
            Packet::Publish(publish) => {
                assert_eq!(publish.pkid, u16::try_from(index).expect("pkid fits") + 1);
                assert_eq!(publish.qos, QoS::AtLeastOnce);
            }
            _ => panic!("remaining packets must be Publish"),
        }
    }
}

#[tokio::test]
async fn broker_smoke_burst_mode() {
    let broker = FakeMqttBroker::bind().await;
    let mut handle = broker.serve_handshake_then(AfterSubAck::Burst(25));

    let mut client = connect_client(broker.addr()).await;
    let outbound = encode_connect_and_subscribe("smoke-burst", TOPIC, 1);
    write_client_packets(&mut client, &outbound, "connect+subscribe").await;

    let mut buf = BytesMut::new();
    let mut state = ClientReadState::default();
    poll_until(&mut client, &mut buf, &mut state, "burst mode", |s| {
        s.connack && s.suback && s.publishes.len() >= 25
    })
    .await;

    assert!(state.connack, "CONNACK decoded");
    assert!(state.suback, "SUBACK decoded");
    assert_eq!(
        state.publishes,
        (1..=25).collect::<Vec<u16>>(),
        "burst publishes arrive in pkid order"
    );

    drop(client);
    let result = join_bounded(&mut handle).await;
    assert_eq!(result, Ok(()), "broker script ends cleanly on client EOF");
    assert!(broker.closed(), "broker observed clean EOF");
    assert_eq!(broker.health(), Some(Ok(())));
    assert!(broker.pubacks().is_empty(), "no client PUBACKs were sent");
}

#[tokio::test]
async fn broker_smoke_one_by_one_mode() {
    let broker = FakeMqttBroker::bind().await;
    let mut handle = broker.serve_handshake_then(AfterSubAck::OneByOneAfterAcks {
        first_two: [1, 2],
        then: 3,
    });

    let mut client = connect_client(broker.addr()).await;
    let outbound = encode_connect_and_subscribe("smoke-one-by-one", TOPIC, 1);
    write_client_packets(&mut client, &outbound, "connect+subscribe").await;

    let mut buf = BytesMut::new();
    let mut state = ClientReadState::default();
    poll_until(
        &mut client,
        &mut buf,
        &mut state,
        "one-by-one bootstrap",
        |s| s.connack && s.suback && s.publishes.len() >= 2,
    )
    .await;
    assert!(state.connack, "CONNACK decoded");
    assert!(state.suback, "SUBACK decoded");
    assert_eq!(state.publishes, vec![1, 2], "only first_two are sent");

    let acks = encode_pubacks(&[1, 2]);
    write_client_packets(&mut client, &acks, "pubacks").await;

    poll_until(
        &mut client,
        &mut buf,
        &mut state,
        "one-by-one gated publish",
        |s| s.publishes.len() >= 3,
    )
    .await;
    assert_eq!(
        state.publishes,
        vec![1, 2, 3],
        "publish 3 is gated on both PUBACKs"
    );

    drop(client);
    let result = join_bounded(&mut handle).await;
    assert_eq!(result, Ok(()), "broker script ends cleanly on client EOF");
    assert!(broker.closed(), "broker observed clean EOF");
    assert_eq!(broker.health(), Some(Ok(())));
    assert_eq!(broker.pubacks(), vec![1, 2]);
}
