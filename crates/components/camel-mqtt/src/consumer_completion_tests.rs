// Completion-slice tests for the MQTT consumer: runtime observability,
// startup readiness signalling, and reconnect exhaustion behavior.

use super::tests::*;
use super::*;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;
use tokio::sync::mpsc;
use tokio::time::timeout;

use camel_component_api::NoopRuntimeObservability;
use camel_component_api::StartupSignal;
use camel_component_api::test_support::RecordingRuntimeObservability;

use crate::config::{AckMode, MqttBrokerConfig};
use crate::test_broker::MultiSessionBroker;
use crate::test_broker::PublishSpec;
use crate::test_broker::SessionScript;
use crate::test_broker::SessionTermination;
use rumqttc::QoS;

type StartupOutcome = Result<(), CamelError>;
type StopOutcome = Result<(), CamelError>;
type ReadyStopOutcome = Result<(StartupOutcome, StopOutcome), String>;
type StopOutcomeDiagnostics = Result<StopOutcome, String>;
type ReadyStopBrokerOutcome = Result<(StartupOutcome, StopOutcome, BrokerResult), String>;

fn consume_op(outcome: &str) -> (String, String, String) {
    (
        "mqtt".to_string(),
        "consume".to_string(),
        outcome.to_string(),
    )
}

fn error_pair(component: &str, label: &str) -> (String, String) {
    (component.to_string(), label.to_string())
}

/// Best-effort bounded teardown for a consumer started through the public
/// `Consumer::start` path, followed by aborting the pipeline and broker tasks.
async fn cleanup_public_consumer(
    consumer: &mut MqttConsumer,
    pipeline_handle: &mut Option<JoinHandle<()>>,
    broker_handle: &mut Option<JoinHandle<Result<(), String>>>,
) {
    let _ = timeout(JOIN_TIMEOUT, consumer.stop()).await;
    let mut loop_handle: Option<JoinHandle<Result<(), CamelError>>> = None;
    cleanup_all(&mut loop_handle, pipeline_handle, broker_handle).await;
}

#[tokio::test]
async fn consumer_records_consume_success_and_failure() {
    let broker = MultiSessionBroker::bind().await;
    let scripts = vec![SessionScript::Accept {
        session_present: false,
        connack_gate: None,
        publishes: vec![
            PublishSpec::new("drain/test", 1, QoS::AtLeastOnce, false, "m1"),
            PublishSpec::new("drain/test", 2, QoS::AtLeastOnce, false, "m2"),
        ],
        termination: SessionTermination::UntilEof,
    }];
    let mut broker_handle = Some(broker.serve(scripts));
    let cancel = CancellationToken::new();
    let rt = RecordingRuntimeObservability::new(true);
    let (loop_handle, pipeline_handle, _) = drive_loop(
        manual_qos1_config(AckMode::Manual),
        broker_config(broker.addr()),
        cancel.clone(),
        Pipeline::FailAt(2, "pipeline-failed"),
        zero_delay_retry(),
        rt.clone(),
    )
    .await;
    let mut loop_handle = Some(loop_handle);
    let mut pipeline_handle = Some(pipeline_handle);

    let outcome: DrainOutcome = async {
        if !poll_until_bounded(DELIVERY_TIMEOUT, || rt.ops().len() == 2).await {
            return Err(format!(
                "stage wait-for-consume-ops: expected 2 ops, got {:?}",
                rt.ops()
            ));
        }
        let loop_result = join_loop_bounded(&mut loop_handle, DELIVERY_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-loop: {reason}"))?;
        if !matches!(
            &loop_result,
            Err(CamelError::ProcessorError(message)) if message == "pipeline-failed"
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
            "consumer_records_consume_success_and_failure diagnostics: \
             stage_reached={reason}, ops={:?}, errors={:?}, records={:?}, fixture_health={:?}",
            rt.ops(),
            rt.errors(),
            broker.records(),
            broker.health(),
        );
        cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
    }
    assert!(
        outcome.is_ok(),
        "consumer_records_consume_success_and_failure failed: {}",
        outcome
            .as_ref()
            .err()
            .map(String::as_str)
            .unwrap_or("unknown failure")
    );
    let (loop_result, broker_result) = outcome.expect("asserted Ok above");
    assert_eq!(
        rt.ops(),
        vec![consume_op("success"), consume_op("failure"),],
        "consume ops must record m1 success then m2 failure"
    );
    assert!(
        rt.errors().contains(&error_pair("mqtt", "e:mqtt:consume")),
        "consume failure must emit the component consume error: {:?}",
        rt.errors()
    );
    assert!(
        rt.errors()
            .contains(&error_pair("route", "b-prime:mqtt:pipeline-failed")),
        "pipeline failure must emit the route pipeline-failed error: {:?}",
        rt.errors()
    );
    assert!(
        matches!(
            &loop_result,
            Err(CamelError::ProcessorError(message)) if message == "pipeline-failed"
        ),
        "loop must return the injected pipeline error, got {loop_result:?}"
    );
    assert_eq!(broker_result, Ok(()), "broker script must end cleanly");
    assert_eq!(
        broker.health(),
        Some(Ok(())),
        "fixture health must be clean"
    );
}

#[tokio::test]
async fn consumer_records_consume_success_on_noack_dispatch() {
    let broker = MultiSessionBroker::bind().await;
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
        termination: SessionTermination::UntilEof,
    }];
    let mut broker_handle = Some(broker.serve(scripts));
    let cancel = CancellationToken::new();
    let rt = RecordingRuntimeObservability::new(true);
    let (loop_handle, pipeline_handle, _) = drive_loop(
        manual_qos1_config(AckMode::Auto),
        broker_config(broker.addr()),
        cancel.clone(),
        Pipeline::SucceedAll,
        zero_delay_retry(),
        rt.clone(),
    )
    .await;
    let mut loop_handle = Some(loop_handle);
    let mut pipeline_handle = Some(pipeline_handle);

    let outcome: DrainOutcome = async {
        if !poll_until_bounded(DELIVERY_TIMEOUT, || rt.ops().len() == 1).await {
            return Err(format!(
                "stage wait-for-consume-ops: expected 1 op, got {:?}",
                rt.ops()
            ));
        }
        cancel.cancel();
        let loop_result = join_loop_bounded(&mut loop_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-loop: {reason}"))?;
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
            "consumer_records_consume_success_on_noack_dispatch diagnostics: \
             stage_reached={reason}, ops={:?}, errors={:?}, records={:?}, fixture_health={:?}",
            rt.ops(),
            rt.errors(),
            broker.records(),
            broker.health(),
        );
        cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
    }
    assert!(
        outcome.is_ok(),
        "consumer_records_consume_success_on_noack_dispatch failed: {}",
        outcome
            .as_ref()
            .err()
            .map(String::as_str)
            .unwrap_or("unknown failure")
    );
    let (loop_result, _) = outcome.expect("asserted Ok above");
    assert_eq!(
        rt.ops(),
        vec![consume_op("success")],
        "noack dispatch must record one consume success"
    );
    assert!(
        matches!(loop_result, Ok(())),
        "consumer loop must return Ok(()) after cancel, got {loop_result:?}"
    );
    assert!(
        rt.errors().is_empty(),
        "noack success must not emit errors: {:?}",
        rt.errors()
    );
}

#[tokio::test]
async fn consumer_switch_off_suppresses_ops_but_keeps_error() {
    let broker = MultiSessionBroker::bind().await;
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
        termination: SessionTermination::UntilEof,
    }];
    let mut broker_handle = Some(broker.serve(scripts));
    let cancel = CancellationToken::new();
    let rt = RecordingRuntimeObservability::new(false);
    let (loop_handle, pipeline_handle, _) = drive_loop(
        manual_qos1_config(AckMode::Manual),
        broker_config(broker.addr()),
        cancel.clone(),
        Pipeline::FailAt(1, "pipeline-failed"),
        zero_delay_retry(),
        rt.clone(),
    )
    .await;
    let mut loop_handle = Some(loop_handle);
    let mut pipeline_handle = Some(pipeline_handle);

    let outcome: DrainOutcome = async {
        let loop_result = join_loop_bounded(&mut loop_handle, DELIVERY_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-loop: {reason}"))?;
        if !matches!(
            &loop_result,
            Err(CamelError::ProcessorError(message)) if message == "pipeline-failed"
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
            "consumer_switch_off_suppresses_ops_but_keeps_error diagnostics: \
             stage_reached={reason}, ops={:?}, errors={:?}, records={:?}, fixture_health={:?}",
            rt.ops(),
            rt.errors(),
            broker.records(),
            broker.health(),
        );
        cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
    }
    assert!(
        outcome.is_ok(),
        "consumer_switch_off_suppresses_ops_but_keeps_error failed: {}",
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
            Err(CamelError::ProcessorError(message)) if message == "pipeline-failed"
        ),
        "loop must return the injected pipeline error, got {loop_result:?}"
    );
    assert!(
        rt.ops().is_empty(),
        "component ops series must stay suppressed when switched off: {:?}",
        rt.ops()
    );
    assert!(
        rt.errors().contains(&error_pair("mqtt", "e:mqtt:consume")),
        "consume failure must emit the component consume error even when ops are off: {:?}",
        rt.errors()
    );
    assert!(
        rt.errors()
            .contains(&error_pair("route", "b-prime:mqtt:pipeline-failed")),
        "pipeline failure must emit the route pipeline-failed error: {:?}",
        rt.errors()
    );
    assert_eq!(broker_result, Ok(()), "broker script must end cleanly");
    assert_eq!(
        broker.health(),
        Some(Ok(())),
        "fixture health must be clean"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn readiness_not_signalled_before_connack() {
    let broker = MultiSessionBroker::bind().await;
    let gate = Arc::new(Notify::new());
    let scripts = vec![SessionScript::Accept {
        session_present: false,
        connack_gate: Some(Arc::clone(&gate)),
        publishes: vec![PublishSpec::new(
            "drain/test",
            1,
            QoS::AtLeastOnce,
            false,
            "m1",
        )],
        termination: SessionTermination::UntilEof,
    }];
    let mut broker_handle = Some(broker.serve(scripts));
    let cancel = CancellationToken::new();
    let (tx, rx) = mpsc::channel(64);
    let counter = Arc::new(AtomicUsize::new(0));
    let mut pipeline_handle = Some(spawn_pipeline(
        rx,
        Arc::clone(&counter),
        Pipeline::SucceedAll,
    ));
    let (signal, startup_rx) = StartupSignal::pair();
    let ctx = ConsumerContext::new(tx, cancel, "route".to_string()).with_startup(signal);
    let mut consumer = MqttConsumer::new(
        manual_qos1_config(AckMode::Manual),
        Arc::new(NoopRuntimeObservability),
        broker_config(broker.addr()),
        "camel".to_string(),
        zero_delay_retry(),
    );

    let outcome: StopOutcomeDiagnostics = async {
        consumer
            .start(ctx)
            .await
            .map_err(|err| format!("stage start: {err}"))?;
        if !poll_until_bounded(DELIVERY_TIMEOUT, || {
            broker
                .records()
                .first()
                .is_some_and(|record| record.client_id.is_some())
        })
        .await
        {
            return Err("stage wait-for-connect: broker did not read CONNECT".to_string());
        }
        match timeout(Duration::from_millis(100), startup_rx.await_ready()).await {
            Err(_elapsed) => {}
            Ok(result) => {
                return Err(format!(
                    "stage pre-connack-readiness: expected pending timeout, got {result:?}"
                ));
            }
        }
        gate.notify_one();
        if !poll_until_bounded(DELIVERY_TIMEOUT, || counter.load(Ordering::SeqCst) == 1).await {
            return Err(format!(
                "stage wait-for-delivery: expected one delivery after CONNACK, got {}",
                counter.load(Ordering::SeqCst)
            ));
        }
        if !poll_until_bounded(JOIN_TIMEOUT, || {
            broker
                .records()
                .first()
                .is_some_and(|record| record.puback_pkids == vec![1])
        })
        .await
        {
            return Err(format!(
                "stage wait-for-puback: expected PUBACK [1], records={:?}",
                broker.records()
            ));
        }
        let stop = timeout(JOIN_TIMEOUT, consumer.stop())
            .await
            .map_err(|_| "stage stop: timed out waiting for consumer stop".to_string())?;
        let broker_result = join_broker_bounded(&mut broker_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-broker: {reason}"))?;
        if broker_result != Ok(()) {
            return Err(format!(
                "stage join-broker: broker script failed: {broker_result:?}"
            ));
        }
        join_pipeline_bounded(&mut pipeline_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-pipeline: {reason}"))?;
        Ok(stop)
    }
    .await;

    if let Err(reason) = &outcome {
        eprintln!(
            "readiness_not_signalled_before_connack diagnostics: \
             stage_reached={reason}, delivered={}, records={:?}, fixture_health={:?}",
            counter.load(Ordering::SeqCst),
            broker.records(),
            broker.health(),
        );
        gate.notify_one();
        cleanup_public_consumer(&mut consumer, &mut pipeline_handle, &mut broker_handle).await;
    }
    assert!(
        outcome.is_ok(),
        "readiness_not_signalled_before_connack failed: {}",
        outcome
            .as_ref()
            .err()
            .map(String::as_str)
            .unwrap_or("unknown failure")
    );
    let stop = outcome.expect("asserted Ok above");
    assert!(
        stop.is_ok(),
        "consumer.stop() must return Ok(()) after the PUBACK barrier, got {stop:?}"
    );
    assert_eq!(
        broker.health(),
        Some(Ok(())),
        "fixture health must be clean"
    );
    let records = broker.records();
    assert_eq!(records.len(), 1, "one session must be recorded");
    assert_eq!(
        records[0].subscribe_pkids,
        vec![1],
        "broker must observe exactly one SUBSCRIBE"
    );
    assert!(records[0].closed, "broker must observe clean EOF");
    assert_eq!(
        records[0].puback_pkids,
        vec![1],
        "broker must observe PUBACK [1] before teardown"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn readiness_signalled_after_connack_and_subscribe() {
    let broker = MultiSessionBroker::bind().await;
    let gate = Arc::new(Notify::new());
    let scripts = vec![SessionScript::Accept {
        session_present: false,
        connack_gate: Some(Arc::clone(&gate)),
        publishes: vec![PublishSpec::new(
            "drain/test",
            1,
            QoS::AtLeastOnce,
            false,
            "m1",
        )],
        termination: SessionTermination::UntilEof,
    }];
    let mut broker_handle = Some(broker.serve(scripts));
    let cancel = CancellationToken::new();
    let (tx, rx) = mpsc::channel(64);
    let counter = Arc::new(AtomicUsize::new(0));
    let mut pipeline_handle = Some(spawn_pipeline(
        rx,
        Arc::clone(&counter),
        Pipeline::SucceedAll,
    ));
    let (signal, startup_rx) = StartupSignal::pair();
    let ctx = ConsumerContext::new(tx, cancel, "route".to_string()).with_startup(signal);
    let mut consumer = MqttConsumer::new(
        manual_qos1_config(AckMode::Manual),
        Arc::new(NoopRuntimeObservability),
        broker_config(broker.addr()),
        "camel".to_string(),
        zero_delay_retry(),
    );

    let outcome: StopOutcomeDiagnostics = async {
        consumer
            .start(ctx)
            .await
            .map_err(|err| format!("stage start: {err}"))?;
        if !poll_until_bounded(DELIVERY_TIMEOUT, || {
            broker
                .records()
                .first()
                .is_some_and(|record| record.client_id.is_some())
        })
        .await
        {
            return Err("stage wait-for-connect: broker did not read CONNECT".to_string());
        }
        gate.notify_one();
        let ready = timeout(DELIVERY_TIMEOUT, startup_rx.await_ready())
            .await
            .map_err(|_| "stage await-ready: timed out waiting for readiness".to_string())?;
        if !matches!(ready, Ok(())) {
            return Err(format!(
                "stage await-ready: expected Ok(()) after CONNACK, got {ready:?}"
            ));
        }
        if !poll_until_bounded(DELIVERY_TIMEOUT, || counter.load(Ordering::SeqCst) == 1).await {
            return Err(format!(
                "stage wait-for-delivery: expected one delivery after readiness, got {}",
                counter.load(Ordering::SeqCst)
            ));
        }
        if !poll_until_bounded(JOIN_TIMEOUT, || {
            broker
                .records()
                .first()
                .is_some_and(|record| record.puback_pkids == vec![1])
        })
        .await
        {
            return Err(format!(
                "stage wait-for-puback: expected PUBACK [1], records={:?}",
                broker.records()
            ));
        }
        let stop = timeout(JOIN_TIMEOUT, consumer.stop())
            .await
            .map_err(|_| "stage stop: timed out waiting for consumer stop".to_string())?;
        let broker_result = join_broker_bounded(&mut broker_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-broker: {reason}"))?;
        if broker_result != Ok(()) {
            return Err(format!(
                "stage join-broker: broker script failed: {broker_result:?}"
            ));
        }
        join_pipeline_bounded(&mut pipeline_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-pipeline: {reason}"))?;
        Ok(stop)
    }
    .await;

    if let Err(reason) = &outcome {
        eprintln!(
            "readiness_signalled_after_connack_and_subscribe diagnostics: \
             stage_reached={reason}, delivered={}, records={:?}, fixture_health={:?}",
            counter.load(Ordering::SeqCst),
            broker.records(),
            broker.health(),
        );
        gate.notify_one();
        cleanup_public_consumer(&mut consumer, &mut pipeline_handle, &mut broker_handle).await;
    }
    assert!(
        outcome.is_ok(),
        "readiness_signalled_after_connack_and_subscribe failed: {}",
        outcome
            .as_ref()
            .err()
            .map(String::as_str)
            .unwrap_or("unknown failure")
    );
    let stop = outcome.expect("asserted Ok above");
    assert!(
        stop.is_ok(),
        "consumer.stop() must return Ok(()) after the PUBACK barrier, got {stop:?}"
    );
    assert_eq!(
        broker.health(),
        Some(Ok(())),
        "fixture health must be clean"
    );
    let records = broker.records();
    assert_eq!(records.len(), 1, "one session must be recorded");
    assert_eq!(
        records[0].subscribe_pkids,
        vec![1],
        "broker must observe exactly one SUBSCRIBE"
    );
    assert_eq!(
        records[0].puback_pkids,
        vec![1],
        "broker must observe PUBACK [1] before teardown"
    );
    assert!(records[0].closed, "broker must observe clean EOF");
}

#[tokio::test]
async fn pre_ready_error_marks_startup_failed() {
    let (signal, startup_rx) = StartupSignal::pair();
    let (tx, rx) = mpsc::channel(64);
    let counter = Arc::new(AtomicUsize::new(0));
    let mut pipeline_handle = Some(spawn_pipeline(
        rx,
        Arc::clone(&counter),
        Pipeline::SucceedAll,
    ));
    let ctx = ConsumerContext::new(tx, CancellationToken::new(), "route".to_string())
        .with_startup(signal);
    let broker = MqttBrokerConfig {
        url: "mqtt://:1883".to_string(),
        username: None,
        password: None,
        tls_ca_cert: None,
    };
    let mut consumer = MqttConsumer::new(
        manual_qos1_config(AckMode::Manual),
        Arc::new(NoopRuntimeObservability),
        broker,
        "camel".to_string(),
        zero_delay_retry(),
    );

    let outcome: ReadyStopOutcome = async {
        consumer
            .start(ctx)
            .await
            .map_err(|err| format!("stage start: {err}"))?;
        let ready = timeout(DELIVERY_TIMEOUT, startup_rx.await_ready())
            .await
            .map_err(|_| "stage await-ready: timed out waiting for failure".to_string())?;
        let stop = timeout(JOIN_TIMEOUT, consumer.stop())
            .await
            .map_err(|_| "stage stop: timed out waiting for consumer stop".to_string())?;
        join_pipeline_bounded(&mut pipeline_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-pipeline: {reason}"))?;
        Ok((ready, stop))
    }
    .await;

    if let Err(reason) = &outcome {
        eprintln!(
            "pre_ready_error_marks_startup_failed diagnostics: \
             stage_reached={reason}, fixture_health=n/a",
        );
        let mut broker_handle: Option<JoinHandle<Result<(), String>>> = None;
        cleanup_public_consumer(&mut consumer, &mut pipeline_handle, &mut broker_handle).await;
    }
    assert!(
        outcome.is_ok(),
        "pre_ready_error_marks_startup_failed failed: {}",
        outcome
            .as_ref()
            .err()
            .map(String::as_str)
            .unwrap_or("unknown failure")
    );
    let (ready, stop) = outcome.expect("asserted Ok above");
    match ready {
        Err(CamelError::RouteError(message)) => {
            assert!(
                message.contains("missing host"),
                "startup failure message must contain 'missing host', got: {message}"
            );
            assert!(
                !message.contains("dropped without resolving"),
                "startup failure must be marked failed, not dropped: {message}"
            );
        }
        other => panic!("expected Err(RouteError) from await_ready, got {other:?}"),
    }
    match stop {
        Err(CamelError::Config(message)) => {
            assert!(
                message.contains("missing host"),
                "consumer.stop() config error must contain 'missing host', got: {message}"
            );
        }
        other => panic!("expected Err(Config) from consumer.stop(), got {other:?}"),
    }
}

#[tokio::test]
async fn reconnect_exhaustion_fails_loop_and_marks_startup_failed() {
    let broker = MultiSessionBroker::bind().await;
    let scripts = vec![
        SessionScript::RejectBeforeConnAck {
            rejected: Arc::new(Notify::new()),
        },
        SessionScript::RejectBeforeConnAck {
            rejected: Arc::new(Notify::new()),
        },
    ];
    let mut broker_handle = Some(broker.serve(scripts));
    let rt = RecordingRuntimeObservability::new(true);
    let policy = NetworkRetryPolicy {
        enabled: true,
        max_attempts: 2,
        initial_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
        jitter_factor: 0.0,
        ..NetworkRetryPolicy::default()
    };
    let (signal, startup_rx) = StartupSignal::pair();
    let (tx, rx) = mpsc::channel(64);
    let counter = Arc::new(AtomicUsize::new(0));
    let mut pipeline_handle = Some(spawn_pipeline(
        rx,
        Arc::clone(&counter),
        Pipeline::SucceedAll,
    ));
    let ctx = ConsumerContext::new(tx, CancellationToken::new(), "route".to_string())
        .with_startup(signal);
    let mut consumer = MqttConsumer::new(
        manual_qos1_config(AckMode::Manual),
        rt.clone(),
        broker_config(broker.addr()),
        "camel".to_string(),
        policy,
    );

    let outcome: ReadyStopBrokerOutcome = async {
        consumer
            .start(ctx)
            .await
            .map_err(|err| format!("stage start: {err}"))?;
        let ready = timeout(DELIVERY_TIMEOUT, startup_rx.await_ready())
            .await
            .map_err(|_| "stage await-ready: timed out waiting for startup failure".to_string())?;
        let stop = timeout(JOIN_TIMEOUT, consumer.stop())
            .await
            .map_err(|_| "stage stop: timed out waiting for consumer stop".to_string())?;
        let broker_result = join_broker_bounded(&mut broker_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-broker: {reason}"))?;
        if broker_result != Ok(()) {
            return Err(format!(
                "stage join-broker: broker script failed: {broker_result:?}"
            ));
        }
        join_pipeline_bounded(&mut pipeline_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-pipeline: {reason}"))?;
        Ok((ready, stop, broker_result))
    }
    .await;

    if let Err(reason) = &outcome {
        eprintln!(
            "reconnect_exhaustion_fails_loop_and_marks_startup_failed diagnostics: \
             stage_reached={reason}, errors={:?}, records={:?}, fixture_health={:?}",
            rt.errors(),
            broker.records(),
            broker.health(),
        );
        cleanup_public_consumer(&mut consumer, &mut pipeline_handle, &mut broker_handle).await;
    }
    assert!(
        outcome.is_ok(),
        "reconnect_exhaustion_fails_loop_and_marks_startup_failed failed: {}",
        outcome
            .as_ref()
            .err()
            .map(String::as_str)
            .unwrap_or("unknown failure")
    );
    let (ready, stop, broker_result) = outcome.expect("asserted Ok above");
    match ready {
        Err(CamelError::RouteError(message)) => assert!(
            message.contains("reconnect attempts exhausted"),
            "startup error must report reconnect exhaustion, got: {message}"
        ),
        other => panic!("expected Err(RouteError) from await_ready, got {other:?}"),
    }
    match stop {
        Err(CamelError::ProcessorError(message)) => assert!(
            message.contains("reconnect attempts exhausted"),
            "stop error must report reconnect exhaustion, got: {message}"
        ),
        other => panic!("expected Err(ProcessorError) from consumer.stop(), got {other:?}"),
    }
    assert_eq!(broker_result, Ok(()), "broker script must end cleanly");
    let records = broker.records();
    assert_eq!(records.len(), 2, "two rejected sessions must be recorded");
    assert!(
        records.iter().all(|record| record.closed),
        "both rejected sessions must record close, records={records:?}"
    );
    assert!(
        rt.errors()
            .contains(&error_pair("route", "e:mqtt:reconnect-exhaustion")),
        "reconnect exhaustion must emit the route reconnect-exhaustion error: {:?}",
        rt.errors()
    );
    assert_eq!(
        broker.health(),
        Some(Ok(())),
        "fixture health must be clean"
    );
}

#[tokio::test]
async fn reconnect_retry_then_recovers_and_resets_attempts() {
    let broker = MultiSessionBroker::bind().await;
    let dispatch_seen = Arc::new(Notify::new());
    let closed = Arc::new(Notify::new());
    let scripts = vec![
        SessionScript::RejectBeforeConnAck {
            rejected: Arc::new(Notify::new()),
        },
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
                dispatch_seen: Arc::clone(&dispatch_seen),
                closed: Arc::clone(&closed),
            },
        },
        SessionScript::Accept {
            session_present: false,
            connack_gate: None,
            publishes: vec![PublishSpec::new(
                "drain/test",
                2,
                QoS::AtLeastOnce,
                false,
                "m2",
            )],
            termination: SessionTermination::UntilEof,
        },
    ];
    let mut broker_handle = Some(broker.serve(scripts));
    let cancel = CancellationToken::new();
    let policy = NetworkRetryPolicy {
        enabled: true,
        max_attempts: 2,
        initial_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
        jitter_factor: 0.0,
        ..NetworkRetryPolicy::default()
    };
    let (loop_handle, pipeline_handle, counter) = drive_loop(
        manual_qos1_config(AckMode::Manual),
        broker_config(broker.addr()),
        cancel.clone(),
        Pipeline::SucceedAll,
        policy,
        Arc::new(NoopRuntimeObservability),
    )
    .await;
    let mut loop_handle = Some(loop_handle);
    let mut pipeline_handle = Some(pipeline_handle);

    let outcome: DrainOutcome = async {
        if !poll_until_bounded(DELIVERY_TIMEOUT, || counter.load(Ordering::SeqCst) == 1).await {
            return Err(format!(
                "stage wait-for-first-delivery: expected one delivery, got {}",
                counter.load(Ordering::SeqCst)
            ));
        }
        dispatch_seen.notify_one();
        wait_notified_bounded(&closed, "session-one close").await?;
        if !poll_until_bounded(DELIVERY_TIMEOUT, || counter.load(Ordering::SeqCst) == 2).await {
            return Err(format!(
                "stage wait-for-second-delivery: expected two deliveries, got {}",
                counter.load(Ordering::SeqCst)
            ));
        }
        cancel.cancel();
        let loop_result = join_loop_bounded(&mut loop_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-loop: {reason}"))?;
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
            "reconnect_retry_then_recovers_and_resets_attempts diagnostics: \
             stage_reached={reason}, delivered={}, records={:?}, fixture_health={:?}",
            counter.load(Ordering::SeqCst),
            broker.records(),
            broker.health(),
        );
        cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
    }
    assert!(
        outcome.is_ok(),
        "reconnect_retry_then_recovers_and_resets_attempts failed: {}",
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
    let records = broker.records();
    assert_eq!(records.len(), 3, "three sessions must be recorded");
    assert!(
        records[0].subscribe_pkids.is_empty(),
        "rejected session zero must not record SUBSCRIBE"
    );
    assert_eq!(
        records[1].subscribe_pkids,
        vec![1],
        "recovered session one must record SUBSCRIBE [1]"
    );
    assert_eq!(
        records[2].subscribe_pkids,
        vec![1],
        "session two after reconnect must record SUBSCRIBE [1]"
    );
    assert_eq!(
        broker.health(),
        Some(Ok(())),
        "fixture health must be clean"
    );
}

#[tokio::test]
async fn reconnect_exhaustion_after_ready_returns_err() {
    let broker = MultiSessionBroker::bind().await;
    let dispatch_seen = Arc::new(Notify::new());
    let closed = Arc::new(Notify::new());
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
                dispatch_seen: Arc::clone(&dispatch_seen),
                closed: Arc::clone(&closed),
            },
        },
        SessionScript::RejectBeforeConnAck {
            rejected: Arc::new(Notify::new()),
        },
    ];
    let mut broker_handle = Some(broker.serve(scripts));
    let policy = NetworkRetryPolicy {
        enabled: true,
        max_attempts: 2,
        initial_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
        jitter_factor: 0.0,
        ..NetworkRetryPolicy::default()
    };
    let (signal, startup_rx) = StartupSignal::pair();
    let rt = RecordingRuntimeObservability::new(true);
    let (tx, rx) = mpsc::channel(64);
    let counter = Arc::new(AtomicUsize::new(0));
    let mut pipeline_handle = Some(spawn_pipeline(
        rx,
        Arc::clone(&counter),
        Pipeline::SucceedAll,
    ));
    let ctx = ConsumerContext::new(tx, CancellationToken::new(), "route".to_string())
        .with_startup(signal);
    let mut consumer = MqttConsumer::new(
        manual_qos1_config(AckMode::Manual),
        rt.clone(),
        broker_config(broker.addr()),
        "camel".to_string(),
        policy,
    );

    let outcome: ReadyStopOutcome = async {
        consumer
            .start(ctx)
            .await
            .map_err(|err| format!("stage start: {err}"))?;
        if !poll_until_bounded(DELIVERY_TIMEOUT, || counter.load(Ordering::SeqCst) == 1).await {
            return Err(format!(
                "stage wait-for-delivery: expected one delivery, got {}",
                counter.load(Ordering::SeqCst)
            ));
        }
        dispatch_seen.notify_one();
        wait_notified_bounded(&closed, "session-zero close").await?;
        // Observability of the exhaustion error is the barrier proving the
        // consumer loop finished its reconnect attempts before stop cancels it.
        if !poll_until_bounded(JOIN_TIMEOUT, || {
            rt.errors()
                .contains(&error_pair("route", "e:mqtt:reconnect-exhaustion"))
        })
        .await
        {
            return Err(format!(
                "stage wait-for-exhaustion: reconnect exhaustion not recorded, errors={:?}",
                rt.errors()
            ));
        }
        let stop = timeout(JOIN_TIMEOUT, consumer.stop())
            .await
            .map_err(|_| "stage stop: timed out waiting for consumer stop".to_string())?;
        match &stop {
            Err(CamelError::ProcessorError(message))
                if message.contains("reconnect attempts exhausted") => {}
            other => {
                return Err(format!(
                    "stage stop: expected reconnect exhaustion ProcessorError, got {other:?}"
                ));
            }
        }
        let ready = timeout(DELIVERY_TIMEOUT, startup_rx.await_ready())
            .await
            .map_err(|_| "stage await-ready: timed out waiting for startup state".to_string())?;
        if !matches!(ready, Ok(())) {
            return Err(format!(
                "stage await-ready: expected lazy Ok(()) once ready, got {ready:?}"
            ));
        }
        let broker_result = join_broker_bounded(&mut broker_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-broker: {reason}"))?;
        if broker_result != Ok(()) {
            return Err(format!(
                "stage join-broker: broker script failed: {broker_result:?}"
            ));
        }
        join_pipeline_bounded(&mut pipeline_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-pipeline: {reason}"))?;
        Ok((stop, ready))
    }
    .await;

    if let Err(reason) = &outcome {
        eprintln!(
            "reconnect_exhaustion_after_ready_returns_err diagnostics: \
             stage_reached={reason}, delivered={}, errors={:?}, records={:?}, fixture_health={:?}",
            counter.load(Ordering::SeqCst),
            rt.errors(),
            broker.records(),
            broker.health(),
        );
        cleanup_public_consumer(&mut consumer, &mut pipeline_handle, &mut broker_handle).await;
    }
    assert!(
        outcome.is_ok(),
        "reconnect_exhaustion_after_ready_returns_err failed: {}",
        outcome
            .as_ref()
            .err()
            .map(String::as_str)
            .unwrap_or("unknown failure")
    );
    let (stop, ready) = outcome.expect("asserted Ok above");
    assert!(
        matches!(ready, Ok(())),
        "await_ready must remain Ok(()) once ready, got {ready:?}"
    );
    match stop {
        Err(CamelError::ProcessorError(message)) => assert!(
            message.contains("reconnect attempts exhausted"),
            "stop error must report reconnect exhaustion, got: {message}"
        ),
        other => panic!("expected Err(ProcessorError) from consumer.stop(), got {other:?}"),
    }
    let records = broker.records();
    assert_eq!(
        records.len(),
        2,
        "session-zero close and session-one rejection must both be recorded"
    );
    assert!(
        rt.errors()
            .contains(&error_pair("route", "e:mqtt:reconnect-exhaustion")),
        "reconnect exhaustion must emit the route reconnect-exhaustion error: {:?}",
        rt.errors()
    );
    assert_eq!(
        broker.health(),
        Some(Ok(())),
        "fixture health must be clean"
    );
}

#[tokio::test]
async fn cancel_while_route_held_returns_ok_without_puback_or_consume_op() {
    let broker = MultiSessionBroker::bind().await;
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
        termination: SessionTermination::UntilEof,
    }];
    let mut broker_handle = Some(broker.serve(scripts));
    let cancel = CancellationToken::new();
    let rt = RecordingRuntimeObservability::new(true);
    let (held_tx, mut held_rx) = mpsc::channel(4);
    let (loop_handle, pipeline_handle, _) = drive_loop(
        manual_qos1_config(AckMode::Manual),
        broker_config(broker.addr()),
        cancel.clone(),
        Pipeline::Held { tx: held_tx },
        zero_delay_retry(),
        rt.clone(),
    )
    .await;
    let mut loop_handle = Some(loop_handle);
    let mut pipeline_handle = Some(pipeline_handle);

    let outcome: DrainOutcome = async {
        let _held_envelope = recv_held_bounded(&mut held_rx, "held route packet 1").await?;
        cancel.cancel();
        let loop_result = join_loop_bounded(&mut loop_handle, JOIN_TIMEOUT)
            .await
            .map_err(|reason| format!("stage join-loop: {reason}"))?;
        if !matches!(loop_result, Ok(())) {
            return Err(format!(
                "stage validate-loop-result: expected Ok(()), got {loop_result:?}"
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
            "cancel_while_route_held_returns_ok_without_puback_or_consume_op diagnostics: \
             stage_reached={reason}, ops={:?}, errors={:?}, records={:?}, fixture_health={:?}",
            rt.ops(),
            rt.errors(),
            broker.records(),
            broker.health(),
        );
        cleanup_all(&mut loop_handle, &mut pipeline_handle, &mut broker_handle).await;
    }
    assert!(
        outcome.is_ok(),
        "cancel_while_route_held_returns_ok_without_puback_or_consume_op failed: {}",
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
    assert_eq!(records.len(), 1, "one session must be recorded");
    assert!(
        records[0].puback_pkids.is_empty(),
        "no PUBACK may be recorded for a cancelled held route, got {:?}",
        records[0].puback_pkids
    );
    assert!(
        rt.ops().is_empty(),
        "cancelled dispatch must not record a consume op: {:?}",
        rt.ops()
    );
    assert!(
        rt.errors().is_empty(),
        "cancelled dispatch must not record an error label: {:?}",
        rt.errors()
    );
}
