//! Fake MQTT 3.1.1 broker harness for `camel-component-mqtt` tests.
//!
//! The broker speaks just enough of the protocol (CONNACK, SUBACK, QoS 1
//! PUBLISH, PUBACK) to drive the consumer task against a scripted wire trace.
//! Everything is bounded: readings and writes are wrapped in an inner timeout
//! so no spawned task can outlive the test's outer deadlines.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::BytesMut;
use rumqttc::QoS;
use rumqttc::mqttbytes::Error;
use rumqttc::mqttbytes::v4::{
    ConnAck, Connect, ConnectReturnCode, Packet, PubAck, PubComp, PubRec, PubRel, Publish, SubAck,
    Subscribe, SubscribeReasonCode,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

const MAX_PACKET_SIZE: usize = 262_144;
const INNER_TIMEOUT: Duration = Duration::from_secs(60);
const TEST_TIMEOUT: Duration = Duration::from_secs(10);
const TOPIC: &str = "drain/test";
const SILENCE_WINDOW: Duration = Duration::from_millis(300);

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

// ─── Producer harness ──────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReceivedPublish {
    pub topic: String,
    pub pkid: Option<u16>,
    pub qos: QoS,
}

#[derive(Debug, Clone)]
pub(crate) enum ProducerScript {
    /// CONNACK; PUBACK echoing each QoS 1 PUBLISH's pkid; ignore PUBREL/others.
    AckQos1,
    /// PUBREC(pkid) on each QoS 2 PUBLISH; PUBCOMP(pkid) on each PUBREL.
    CompleteQos2,
    /// CONNACK; never ack any publish.
    WithholdPubAck,
    /// PUBREC(pkid) on QoS 2 PUBLISH; never PUBCOMP (even after PUBREL);
    /// record each received PUBREL pkid.
    PubRecNoPubComp,
    /// Respond PUBACK(pkid) to a QoS 2 PUBLISH (mismatched ack fixture).
    PubAckForQos2,
    /// Read CONNECT; never respond.
    WithholdConnack,
    /// First accepted connection: CONNACK, record publishes, close once
    /// `drop_after` publishes arrived (no acks); later connections behave
    /// like `AckQos1`.
    DropThenAck { drop_after: u16 },
    /// PUBACK QoS 1 publishes whose topic is listed in `ack_topics`; withhold
    /// acknowledgement for every other publish.
    WithholdPubAckExcept { ack_topics: Vec<String> },
}

pub(crate) struct ProducerBroker {
    addr: SocketAddr,
    listener: Arc<TcpListener>,
    publishes: Arc<Mutex<Vec<ReceivedPublish>>>,
    pubrels: Arc<Mutex<Vec<u16>>>,
    connections: Arc<AtomicU16>,
}

impl ProducerBroker {
    pub(crate) async fn bind() -> Self {
        let listener = match timeout(INNER_TIMEOUT, TcpListener::bind(("127.0.0.1", 0))).await {
            Ok(Ok(listener)) => listener,
            Ok(Err(err)) => panic!("producer broker bind failed: {err}"),
            Err(_) => panic!("producer broker bind timed out"),
        };
        let addr = listener.local_addr().expect("producer broker local addr");
        Self {
            addr,
            listener: Arc::new(listener),
            publishes: Arc::new(Mutex::new(Vec::new())),
            pubrels: Arc::new(Mutex::new(Vec::new())),
            connections: Arc::new(AtomicU16::new(0)),
        }
    }

    pub(crate) fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub(crate) fn received_publishes(&self) -> Vec<ReceivedPublish> {
        self.publishes.lock().expect("publishes lock").clone()
    }

    pub(crate) fn received_pubrels(&self) -> Vec<u16> {
        self.pubrels.lock().expect("pubrels lock").clone()
    }

    pub(crate) fn serve(&self, script: ProducerScript) -> JoinHandle<Result<(), String>> {
        let listener = Arc::clone(&self.listener);
        let publishes = Arc::clone(&self.publishes);
        let pubrels = Arc::clone(&self.pubrels);
        let connections = Arc::clone(&self.connections);

        tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                let (stream, _peer) = match timeout(INNER_TIMEOUT, listener.accept()).await {
                    Ok(Ok(accepted)) => accepted,
                    Ok(Err(err)) => return Err(format!("producer broker accept failed: {err}")),
                    Err(_) => return Err("producer broker accept timed out".to_string()),
                };
                let connection_index = connections.fetch_add(1, Ordering::SeqCst);
                let publishes = Arc::clone(&publishes);
                let pubrels = Arc::clone(&pubrels);
                tasks.spawn(run_producer_connection(
                    stream,
                    connection_index,
                    script.clone(),
                    publishes,
                    pubrels,
                ));
                while tasks.try_join_next().is_some() {}
            }
        })
    }
}

async fn run_producer_connection(
    mut stream: TcpStream,
    connection_index: u16,
    script: ProducerScript,
    publishes: Arc<Mutex<Vec<ReceivedPublish>>>,
    pubrels: Arc<Mutex<Vec<u16>>>,
) -> Result<(), String> {
    let effective = match script {
        ProducerScript::DropThenAck { .. } if connection_index > 0 => ProducerScript::AckQos1,
        other => other,
    };
    let mut read_buf = BytesMut::with_capacity(4096);
    let mut publish_count: u16 = 0;

    loop {
        loop {
            let packet = match Packet::read(&mut read_buf, MAX_PACKET_SIZE) {
                Ok(packet) => packet,
                Err(Error::InsufficientBytes(_)) => break,
                Err(err) => return Err(format!("producer broker decode failed: {err}")),
            };
            match packet {
                Packet::Connect(_) => {
                    if !matches!(&effective, ProducerScript::WithholdConnack) {
                        let response = encode_connack();
                        write_bounded(&mut stream, &response, "producer connack").await?;
                    }
                }
                Packet::Publish(publish) => {
                    let pkid = publish.pkid;
                    let qos = publish.qos;
                    let topic = String::from_utf8_lossy(&publish.topic).into_owned();
                    let received = ReceivedPublish {
                        topic: topic.clone(),
                        pkid: (pkid != 0).then_some(pkid),
                        qos,
                    };
                    publishes.lock().expect("publishes lock").push(received);
                    publish_count = publish_count.saturating_add(1);
                    match &effective {
                        ProducerScript::AckQos1 => {
                            if qos == QoS::AtLeastOnce {
                                let response = encode_puback(pkid);
                                write_bounded(&mut stream, &response, "producer puback").await?;
                            }
                        }
                        ProducerScript::CompleteQos2 | ProducerScript::PubRecNoPubComp => {
                            if qos == QoS::ExactlyOnce {
                                let response = encode_pubrec(pkid);
                                write_bounded(&mut stream, &response, "producer pubrec").await?;
                            }
                        }
                        ProducerScript::WithholdPubAck | ProducerScript::WithholdConnack => {}
                        ProducerScript::PubAckForQos2 => {
                            if qos == QoS::ExactlyOnce {
                                let response = encode_puback(pkid);
                                write_bounded(&mut stream, &response, "producer puback for qos2")
                                    .await?;
                            }
                        }
                        ProducerScript::DropThenAck { drop_after } => {
                            if connection_index == 0 && publish_count >= *drop_after {
                                return Ok(());
                            }
                        }
                        ProducerScript::WithholdPubAckExcept { ack_topics } => {
                            if qos == QoS::AtLeastOnce
                                && ack_topics
                                    .iter()
                                    .any(|ack_topic| ack_topic.as_str() == topic.as_str())
                            {
                                let response = encode_puback(pkid);
                                write_bounded(&mut stream, &response, "producer puback except")
                                    .await?;
                            }
                        }
                    }
                }
                Packet::PubRel(pubrel) => match &effective {
                    ProducerScript::CompleteQos2 => {
                        let response = encode_pubcomp(pubrel.pkid);
                        write_bounded(&mut stream, &response, "producer pubcomp").await?;
                    }
                    ProducerScript::PubRecNoPubComp => {
                        pubrels.lock().expect("pubrels lock").push(pubrel.pkid);
                    }
                    _ => {}
                },
                _ => {}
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
            Ok(Err(err)) => return Err(format!("producer broker socket read failed: {err}")),
            Err(_) => return Err("producer broker read timed out".to_string()),
        }
    }
}

fn encode_puback(pkid: u16) -> BytesMut {
    let mut buf = BytesMut::new();
    PubAck::new(pkid).write(&mut buf).expect("puback encode");
    buf
}

fn encode_pubrec(pkid: u16) -> BytesMut {
    let mut buf = BytesMut::new();
    PubRec::new(pkid).write(&mut buf).expect("pubrec encode");
    buf
}

fn encode_pubcomp(pkid: u16) -> BytesMut {
    let mut buf = BytesMut::new();
    PubComp::new(pkid).write(&mut buf).expect("pubcomp encode");
    buf
}

fn encode_pubrel(pkid: u16) -> BytesMut {
    let mut buf = BytesMut::new();
    PubRel::new(pkid).write(&mut buf).expect("pubrel encode");
    buf
}

fn encode_connect(client_id: &str) -> BytesMut {
    let mut buf = BytesMut::new();
    Connect::new(client_id)
        .write(&mut buf)
        .expect("connect encode");
    buf
}

fn encode_client_publish(topic: &str, qos: QoS, pkid: u16, payload: &str) -> BytesMut {
    let mut buf = BytesMut::new();
    let mut publish = Publish::new(topic, qos, payload.to_string());
    publish.pkid = pkid;
    publish.write(&mut buf).expect("client publish encode");
    buf
}

enum ReadOutcome {
    Packet(Packet),
    Eof,
}

async fn read_packet_or_eof(
    stream: &mut TcpStream,
    buf: &mut BytesMut,
) -> Result<ReadOutcome, String> {
    loop {
        match Packet::read(buf, MAX_PACKET_SIZE) {
            Ok(packet) => return Ok(ReadOutcome::Packet(packet)),
            Err(Error::InsufficientBytes(_)) => {}
            Err(err) => return Err(format!("client decode failed: {err}")),
        }
        match stream.read_buf(buf).await {
            Ok(0) => return Ok(ReadOutcome::Eof),
            Ok(_) => {}
            Err(err) => return Err(format!("client read failed: {err}")),
        }
    }
}

async fn read_packet_bounded(stream: &mut TcpStream, buf: &mut BytesMut, label: &str) -> Packet {
    match timeout(TEST_TIMEOUT, read_packet_or_eof(stream, buf)).await {
        Ok(Ok(ReadOutcome::Packet(packet))) => packet,
        Ok(Ok(ReadOutcome::Eof)) => panic!("{label}: unexpected eof from broker"),
        Ok(Err(err)) => panic!("{label}: {err}"),
        Err(_) => panic!("{label}: timed out waiting for broker packet"),
    }
}

async fn connect_and_connack(stream: &mut TcpStream, client_id: &str) {
    let connect = encode_connect(client_id);
    write_client_packets(stream, &connect, "connect").await;
    let mut buf = BytesMut::new();
    match read_packet_bounded(stream, &mut buf, "connack").await {
        Packet::ConnAck(_) => {}
        other => panic!("{client_id}: expected CONNACK as first packet, got {other:?}"),
    }
}

async fn wait_until_bounded(mut done: impl FnMut() -> bool, label: &str) {
    let poll = async {
        loop {
            if done() {
                return;
            }
            tokio::task::yield_now().await;
        }
    };
    match timeout(TEST_TIMEOUT, poll).await {
        Ok(()) => {}
        Err(_) => panic!("{label}: timed out waiting for broker state"),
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

// ─── Producer harness tests ────────────────────────────────────────────────

#[tokio::test]
async fn producer_harness_ackqos1_echoes_pkid() {
    let broker = ProducerBroker::bind().await;
    let handle = broker.serve(ProducerScript::AckQos1);

    let mut client = connect_client(broker.addr()).await;
    connect_and_connack(&mut client, "ack-qos1").await;

    let publish = encode_client_publish("p/t", QoS::AtLeastOnce, 7, "hello");
    write_client_packets(&mut client, &publish, "publish").await;

    let mut buf = BytesMut::new();
    match read_packet_bounded(&mut client, &mut buf, "puback").await {
        Packet::PubAck(ack) => assert_eq!(ack.pkid, 7, "PUBACK echoes the publish pkid"),
        other => panic!("expected PUBACK, got {other:?}"),
    }

    assert_eq!(
        broker.received_publishes(),
        vec![ReceivedPublish {
            topic: "p/t".to_string(),
            pkid: Some(7),
            qos: QoS::AtLeastOnce,
        }],
        "exactly one publish recorded"
    );
    handle.abort();
}

#[tokio::test]
async fn producer_harness_puback_for_qos2_fixture() {
    let broker = ProducerBroker::bind().await;
    let handle = broker.serve(ProducerScript::PubAckForQos2);

    let mut client = connect_client(broker.addr()).await;
    connect_and_connack(&mut client, "puback-qos2").await;

    let publish = encode_client_publish("p/t", QoS::ExactlyOnce, 3, "mismatch");
    write_client_packets(&mut client, &publish, "qos2 publish").await;

    let mut buf = BytesMut::new();
    match read_packet_bounded(&mut client, &mut buf, "puback for qos2").await {
        Packet::PubAck(ack) => assert_eq!(ack.pkid, 3, "PUBACK echoes the QoS 2 pkid"),
        other => panic!("expected PUBACK, got {other:?}"),
    }

    let received = broker.received_publishes();
    assert_eq!(received.len(), 1, "one publish recorded");
    assert_eq!(received[0].pkid, Some(3));
    assert_eq!(received[0].qos, QoS::ExactlyOnce);
    handle.abort();
}

#[tokio::test]
async fn producer_harness_completeqos2_pubrec_then_pubcomp() {
    let broker = ProducerBroker::bind().await;
    let handle = broker.serve(ProducerScript::CompleteQos2);

    let mut client = connect_client(broker.addr()).await;
    connect_and_connack(&mut client, "complete-qos2").await;

    let publish = encode_client_publish("p/t", QoS::ExactlyOnce, 5, "qos2");
    write_client_packets(&mut client, &publish, "qos2 publish").await;

    let mut buf = BytesMut::new();
    match read_packet_bounded(&mut client, &mut buf, "pubrec").await {
        Packet::PubRec(rec) => assert_eq!(rec.pkid, 5, "PUBREC carries the publish pkid"),
        other => panic!("expected PUBREC, got {other:?}"),
    }

    let pubrel = encode_pubrel(5);
    write_client_packets(&mut client, &pubrel, "pubrel").await;

    match read_packet_bounded(&mut client, &mut buf, "pubcomp").await {
        Packet::PubComp(comp) => assert_eq!(comp.pkid, 5, "PUBCOMP carries the pubrel pkid"),
        other => panic!("expected PUBCOMP, got {other:?}"),
    }
    handle.abort();
}

#[tokio::test]
async fn producer_harness_withhold_connack_silent() {
    let broker = ProducerBroker::bind().await;
    let handle = broker.serve(ProducerScript::WithholdConnack);

    let mut client = connect_client(broker.addr()).await;
    let connect = encode_connect("withhold-connack");
    write_client_packets(&mut client, &connect, "connect").await;

    let mut buf = BytesMut::new();
    let result = timeout(SILENCE_WINDOW, read_packet_or_eof(&mut client, &mut buf)).await;
    assert!(
        result.is_err(),
        "WithholdConnack must not answer CONNECT within the silence window"
    );
    handle.abort();
}

#[tokio::test]
async fn producer_harness_withhold_puback_silent() {
    let broker = ProducerBroker::bind().await;
    let handle = broker.serve(ProducerScript::WithholdPubAck);

    let mut client = connect_client(broker.addr()).await;
    connect_and_connack(&mut client, "withhold-puback").await;

    let publish = encode_client_publish("p/t", QoS::AtLeastOnce, 9, "silent");
    write_client_packets(&mut client, &publish, "publish").await;

    let mut buf = BytesMut::new();
    let result = timeout(SILENCE_WINDOW, read_packet_or_eof(&mut client, &mut buf)).await;
    assert!(
        result.is_err(),
        "WithholdPubAck must not send PUBACK within the silence window"
    );

    wait_until_bounded(
        || {
            broker
                .received_publishes()
                .iter()
                .any(|publish| publish.pkid == Some(9))
        },
        "withhold puback recorded publish",
    )
    .await;
    assert_eq!(broker.received_publishes().len(), 1);
    handle.abort();
}

#[tokio::test]
async fn producer_harness_pubrecnopubcomp_records_pubrel() {
    let broker = ProducerBroker::bind().await;
    let handle = broker.serve(ProducerScript::PubRecNoPubComp);

    let mut client = connect_client(broker.addr()).await;
    connect_and_connack(&mut client, "pubrec-nopubcomp").await;

    let publish = encode_client_publish("p/t", QoS::ExactlyOnce, 4, "qos2");
    write_client_packets(&mut client, &publish, "qos2 publish").await;

    let mut buf = BytesMut::new();
    match read_packet_bounded(&mut client, &mut buf, "pubrec").await {
        Packet::PubRec(rec) => assert_eq!(rec.pkid, 4, "PUBREC carries the publish pkid"),
        other => panic!("expected PUBREC, got {other:?}"),
    }

    let pubrel = encode_pubrel(4);
    write_client_packets(&mut client, &pubrel, "pubrel").await;

    wait_until_bounded(
        || broker.received_pubrels() == vec![4],
        "pubrec-nopubcomp recorded pubrel",
    )
    .await;

    let result = timeout(SILENCE_WINDOW, read_packet_or_eof(&mut client, &mut buf)).await;
    assert!(
        result.is_err(),
        "PubRecNoPubComp must not send PUBCOMP within the silence window"
    );
    assert_eq!(broker.received_pubrels(), vec![4]);
    handle.abort();
}

#[tokio::test]
async fn producer_harness_drop_then_ack_serves_reconnect() {
    let broker = ProducerBroker::bind().await;
    let handle = broker.serve(ProducerScript::DropThenAck { drop_after: 1 });

    // Connection 1: handshake, publish, then the broker drops the socket.
    let mut first = connect_client(broker.addr()).await;
    connect_and_connack(&mut first, "drop-then-ack-1").await;
    let publish = encode_client_publish("p/t", QoS::AtLeastOnce, 1, "first");
    write_client_packets(&mut first, &publish, "first publish").await;

    let mut first_buf = BytesMut::new();
    let outcome = timeout(TEST_TIMEOUT, read_packet_or_eof(&mut first, &mut first_buf)).await;
    match outcome {
        Ok(Ok(ReadOutcome::Eof)) => {}
        Ok(Ok(_)) => panic!("expected EOF after drop_after publishes, got a packet"),
        Ok(Err(err)) => panic!("first connection read failed: {err}"),
        Err(_) => panic!("first connection EOF read timed out"),
    }

    // Connection 2: fresh-session reconnect gets normal QoS 1 acks.
    let mut second = connect_client(broker.addr()).await;
    connect_and_connack(&mut second, "drop-then-ack-2").await;
    let publish = encode_client_publish("p/t", QoS::AtLeastOnce, 1, "second");
    write_client_packets(&mut second, &publish, "second publish").await;

    let mut second_buf = BytesMut::new();
    match read_packet_bounded(&mut second, &mut second_buf, "reconnect puback").await {
        Packet::PubAck(ack) => assert_eq!(ack.pkid, 1, "reconnected session acks QoS 1"),
        other => panic!("expected PUBACK on reconnect, got {other:?}"),
    }

    wait_until_bounded(
        || broker.received_publishes().len() == 2,
        "drop-then-ack two recorded publishes",
    )
    .await;
    assert_eq!(
        broker.received_publishes().len(),
        2,
        "one publish per connection"
    );
    handle.abort();
}

#[tokio::test]
async fn producer_harness_withhold_puback_except_selective() {
    let broker = ProducerBroker::bind().await;
    let handle = broker.serve(ProducerScript::WithholdPubAckExcept {
        ack_topics: vec!["ack/me".to_string()],
    });

    let mut client = connect_client(broker.addr()).await;
    connect_and_connack(&mut client, "withhold-puback-except").await;

    let ack_publish = encode_client_publish("ack/me", QoS::AtLeastOnce, 11, "acked");
    write_client_packets(&mut client, &ack_publish, "listed publish").await;

    let mut buf = BytesMut::new();
    match read_packet_bounded(&mut client, &mut buf, "selective puback").await {
        Packet::PubAck(ack) => assert_eq!(ack.pkid, 11, "listed topic gets its PUBACK"),
        other => panic!("expected PUBACK for listed topic, got {other:?}"),
    }

    let withheld_publish = encode_client_publish("hold/me", QoS::AtLeastOnce, 12, "withheld");
    write_client_packets(&mut client, &withheld_publish, "unlisted publish").await;

    let mut buf = BytesMut::new();
    let result = timeout(SILENCE_WINDOW, read_packet_or_eof(&mut client, &mut buf)).await;
    assert!(
        result.is_err(),
        "WithholdPubAckExcept must not PUBACK an unlisted topic within the silence window"
    );

    wait_until_bounded(
        || broker.received_publishes().len() == 2,
        "withhold-puback-except recorded publishes",
    )
    .await;
    let received = broker.received_publishes();
    assert_eq!(received[0].topic, "ack/me");
    assert_eq!(received[1].topic, "hold/me");
    handle.abort();
}
