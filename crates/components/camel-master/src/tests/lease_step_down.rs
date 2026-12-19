//! Leadership-task error exits routed through the graceful tail
//! (master-lease-step-down Task 1.2). Shared mocks/helpers live in the tests
//! module root (tests.rs).

use super::*;

/// Bounded notification wait: latch tests carry no sleeps and no polling.
async fn await_notify(n: &Notify) -> bool {
    timeout(Duration::from_secs(5), n.notified()).await.is_ok()
}

/// Count `create_error` lifecycle observations for `reason` on the shared
/// test lock/route pair.
fn create_error_events(metrics: &RecordingMetricsCollector, reason: &str) -> usize {
    metrics
        .counters_named("master_delegate_lifecycle_total")
        .iter()
        .filter(|(_, labels)| *labels == expected_lifecycle_labels("create_error", reason))
        .count()
}

/// Shared exit-test template (tests 1-4): the graceful tail must reach the
/// latch-gated lease `step_down()`, remain pending while the latch is held
/// (the `Drop` path would have finished the task already), then complete
/// after release so `stop()` propagates the task's terminating error.
async fn assert_exits_through_tail(
    master: &mut MasterConsumer,
    leadership: &FakeLeadershipService,
    expected_fragment: &str,
) -> CamelError {
    assert!(
        await_notify(&leadership.step_down_entered()).await,
        "graceful tail must invoke lease step_down within 5s"
    );
    assert!(
        !master
            .leadership_task
            .as_ref()
            .expect("leadership task must be running")
            .is_finished(),
        "task must still be pending inside the latch-gated step_down"
    );
    leadership.release_step_down().notify_one();
    assert!(
        await_notify(&leadership.ack_notify()).await,
        "step_down release must be acknowledged within 5s"
    );
    // `stop()` returns the task's error only when the task is already
    // finished at its sample point. Await the bounded background proxy
    // (which resolves after the leadership task's final poll) so that
    // sample is deterministically `finished == true`.
    let proxy = master
        .background_task_handle()
        .expect("leadership task proxy must exist");
    let proxy_outcome = timeout(Duration::from_secs(5), proxy)
        .await
        .expect("proxy completion: leadership task must finish within 5s")
        .expect("leadership task proxy must not panic");
    let proxy_err = proxy_outcome.expect_err("leadership task must terminate with an error");
    assert!(
        proxy_err.to_string().contains(expected_fragment),
        "unexpected proxy error: {proxy_err}"
    );
    let err = master
        .stop()
        .await
        .expect_err("stop() must propagate the task's terminating error");
    assert!(
        err.to_string().contains(expected_fragment),
        "unexpected error: {err}"
    );
    assert_eq!(
        leadership.step_down_acks(),
        1,
        "graceful shutdown must invoke step_down exactly once"
    );
    err
}

#[tokio::test]
async fn initial_snapshot_permanent_exits_through_tail() {
    let leadership = Arc::new(FakeLeadershipService::new(Some(
        LeadershipEvent::StartedLeading,
    )));
    let metrics = Arc::new(RecordingMetricsCollector {
        events: Mutex::new(Vec::new()),
    });
    let (mut master, leadership, metrics, endpoint_calls, consumer_calls, _exit_probe) =
        build_endpoint_error_seq_master(
            leadership,
            vec![Some(CamelError::EndpointCreationFailed(
                "permanent initial snapshot failure".to_string(),
            ))],
            30,
            metrics,
        );
    leadership.arm_step_down_latch();

    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), METRICS_TEST_ROUTE.to_string());
    master.start(ctx).await.unwrap();

    assert_exits_through_tail(
        &mut master,
        &leadership,
        "permanent initial snapshot failure",
    )
    .await;

    assert_eq!(start_error_events(&metrics, "transient"), 0);
    assert_eq!(start_error_events(&metrics, "permanent"), 0);
    assert_eq!(endpoint_calls.load(Ordering::SeqCst), 1);
    assert_eq!(consumer_calls.load(Ordering::SeqCst), 0);
    cancel.cancel();
}

#[tokio::test]
async fn watch_construction_permanent_exits_through_tail_with_attribution() {
    let leadership = Arc::new(FakeLeadershipService::new(Some(
        LeadershipEvent::StartedLeading,
    )));
    let metrics = Arc::new(RecordingMetricsCollector {
        events: Mutex::new(Vec::new()),
    });
    let (mut master, leadership, metrics, endpoint_calls, consumer_calls, exit_probe) =
        build_endpoint_error_seq_master(
            leadership,
            vec![
                None,
                Some(CamelError::EndpointCreationFailed(
                    "permanent watch failure".to_string(),
                )),
            ],
            30,
            metrics,
        );
    leadership.arm_step_down_latch();

    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), METRICS_TEST_ROUTE.to_string());
    master.start(ctx).await.unwrap();

    let first = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("initial delegate must deliver an exchange within 5s")
        .expect("channel must stay open");
    assert_eq!(first.exchange.input.body.as_text(), Some("ok"));

    // Leadership loss drains the delegate; once its `start()` future returns,
    // the state is Inactive and `is_leading == false`, so no tick can
    // construct until the watch event below.
    leadership.emit(LeadershipEvent::StoppedLeading).await;
    assert!(
        await_notify(&exit_probe).await,
        "first delegate's start() must return on leadership loss within 5s"
    );
    leadership.leader_epoch().store(2, Ordering::Release);
    leadership.emit(LeadershipEvent::StartedLeading).await;

    assert_exits_through_tail(&mut master, &leadership, "permanent watch failure").await;

    assert_eq!(create_error_events(&metrics, "permanent"), 1);
    assert_eq!(start_error_events(&metrics, "transient"), 0);
    assert_eq!(start_error_events(&metrics, "permanent"), 0);
    assert_eq!(endpoint_calls.load(Ordering::SeqCst), 2);
    assert_eq!(consumer_calls.load(Ordering::SeqCst), 1);
    cancel.cancel();
}

#[tokio::test]
async fn stale_stamp_redispatch_permanent_exits_through_tail() {
    let leadership = Arc::new(FakeLeadershipService::new(Some(
        LeadershipEvent::StartedLeading,
    )));
    let metrics = Arc::new(RecordingMetricsCollector {
        events: Mutex::new(Vec::new()),
    });
    let (mut master, leadership, metrics, endpoint_calls, consumer_calls, _exit_probe) =
        build_endpoint_error_seq_master(
            leadership,
            vec![
                None,
                Some(CamelError::EndpointCreationFailed(
                    "permanent stale-stamp failure".to_string(),
                )),
            ],
            30,
            metrics,
        );
    leadership.arm_step_down_latch();

    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), METRICS_TEST_ROUTE.to_string());
    master.start(ctx).await.unwrap();

    let first = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("initial delegate must deliver an exchange within 5s")
        .expect("channel must stay open");
    assert_eq!(first.exchange.input.body.as_text(), Some("ok"));

    // Epoch advance without a watch delivery: the retry tick's stale-stamp
    // detection must be the only constructor.
    leadership.leader_epoch().store(2, Ordering::Release);

    assert_exits_through_tail(&mut master, &leadership, "permanent stale-stamp failure").await;

    assert_eq!(create_error_events(&metrics, "permanent"), 1);
    assert_eq!(start_error_events(&metrics, "transient"), 0);
    assert_eq!(start_error_events(&metrics, "permanent"), 0);
    assert_eq!(endpoint_calls.load(Ordering::SeqCst), 2);
    assert_eq!(consumer_calls.load(Ordering::SeqCst), 1);
    cancel.cancel();
}

#[tokio::test]
async fn acquisition_redispatch_permanent_exits_through_tail() {
    let leadership = Arc::new(FakeLeadershipService::new(Some(
        LeadershipEvent::StartedLeading,
    )));
    let metrics = Arc::new(RecordingMetricsCollector {
        events: Mutex::new(Vec::new()),
    });
    let (mut master, leadership, metrics, endpoint_calls, consumer_calls, _exit_probe) =
        build_endpoint_error_seq_master(
            leadership,
            vec![
                Some(transient_io_error()),
                Some(CamelError::EndpointCreationFailed(
                    "permanent acquisition failure".to_string(),
                )),
            ],
            30,
            metrics,
        );
    leadership.arm_step_down_latch();

    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), METRICS_TEST_ROUTE.to_string());
    master.start(ctx).await.unwrap();

    // Both endpoint creates fail before any consumer is created.
    assert_exits_through_tail(&mut master, &leadership, "permanent acquisition failure").await;

    assert_eq!(create_error_events(&metrics, "transient"), 1);
    assert_eq!(create_error_events(&metrics, "permanent"), 1);
    assert_eq!(start_error_events(&metrics, "transient"), 0);
    assert_eq!(start_error_events(&metrics, "permanent"), 0);
    assert_eq!(endpoint_calls.load(Ordering::SeqCst), 2);
    assert_eq!(consumer_calls.load(Ordering::SeqCst), 0);
    cancel.cancel();
}

#[tokio::test]
async fn stale_stamp_drain_permanent_classified_once_through_tail() {
    let (mut master, leadership, metrics, endpoint_calls, consumer_calls) = start_error_fixture(
        ConsumerFault::ErrorOnCancel(CamelError::EndpointCreationFailed(
            "permanent stale-stamp drain failure".to_string(),
        )),
        30,
    );
    leadership.arm_step_down_latch();

    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), METRICS_TEST_ROUTE.to_string());
    master.start(ctx).await.unwrap();

    let first = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("initial delegate must deliver an exchange within 5s")
        .expect("channel must stay open");
    assert_eq!(first.exchange.input.body.as_text(), Some("ok"));

    // Epoch advance without a watch delivery: the retry tick's stale-stamp
    // detection dispatches StartedLeading; its internal term-bump drain
    // cancels the delegate, whose permanent failure must be classified once.
    leadership.leader_epoch().store(2, Ordering::Release);

    assert_exits_through_tail(
        &mut master,
        &leadership,
        "permanent stale-stamp drain failure",
    )
    .await;

    assert_eq!(start_error_events(&metrics, "permanent"), 1);
    assert_eq!(start_error_events(&metrics, "transient"), 0);
    assert_eq!(endpoint_calls.load(Ordering::SeqCst), 1);
    assert_eq!(consumer_calls.load(Ordering::SeqCst), 1);
    cancel.cancel();
}

#[tokio::test]
async fn watch_teardown_transient_classified_once_no_replacement() {
    let (mut master, leadership, metrics, endpoint_calls, consumer_calls) =
        start_error_fixture(ConsumerFault::ErrorOnCancel(transient_io_error()), 30);
    leadership.arm_step_down_latch();

    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), METRICS_TEST_ROUTE.to_string());
    master.start(ctx).await.unwrap();

    let first = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("initial delegate must deliver an exchange within 5s")
        .expect("channel must stay open");
    assert_eq!(first.exchange.input.body.as_text(), Some("ok"));

    // Leadership loss drains the delegate; its transient teardown failure is
    // classified once and ends the task without a replacement create.
    leadership.emit(LeadershipEvent::StoppedLeading).await;

    assert_exits_through_tail(&mut master, &leadership, "boom").await;

    assert_eq!(start_error_events(&metrics, "transient"), 1);
    assert_eq!(start_error_events(&metrics, "permanent"), 0);
    assert_eq!(endpoint_calls.load(Ordering::SeqCst), 1);
    assert_eq!(consumer_calls.load(Ordering::SeqCst), 1);
    cancel.cancel();
}

#[tokio::test]
async fn unreleased_step_down_times_out_preserving_error() {
    let leadership = Arc::new(FakeLeadershipService::new(Some(
        LeadershipEvent::StartedLeading,
    )));
    let metrics = Arc::new(RecordingMetricsCollector {
        events: Mutex::new(Vec::new()),
    });
    let (mut master, leadership, _metrics, _endpoint_calls, _consumer_calls, _exit_probe) =
        build_endpoint_error_seq_master(
            leadership,
            vec![Some(CamelError::EndpointCreationFailed(
                "permanent unreleased-latch failure".to_string(),
            ))],
            30,
            metrics,
        );
    leadership.arm_step_down_latch();

    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), METRICS_TEST_ROUTE.to_string());
    master.start(ctx).await.unwrap();

    assert!(
        await_notify(&leadership.step_down_entered()).await,
        "graceful tail must invoke lease step_down within 5s"
    );
    // The latch is NEVER released: the tail's drain-timeout bound must still
    // end the task. `stop()` propagates the task's error only when the task
    // is already finished at its sample point, so first wait (bounded) for
    // the task's outcome via the background proxy.
    let proxy = master
        .background_task_handle()
        .expect("leadership task proxy handle must exist");
    let outcome = timeout(Duration::from_secs(2), proxy)
        .await
        .expect("leadership task must finish under the drain-timeout bound")
        .expect("leadership task proxy must not panic");
    let proxy_err = outcome.expect_err("task must end with its fatal error");
    assert!(
        proxy_err
            .to_string()
            .contains("permanent unreleased-latch failure"),
        "unexpected task outcome: {proxy_err}"
    );
    let err = master
        .stop()
        .await
        .expect_err("stop() must preserve the task's original permanent error");
    assert!(
        matches!(err, CamelError::EndpointCreationFailed(_))
            && err
                .to_string()
                .contains("permanent unreleased-latch failure"),
        "stop() must discard the timed-out step_down result and preserve the original error: {err}"
    );
    assert_eq!(
        leadership.step_down_acks(),
        0,
        "an unreleased latch must never acknowledge"
    );
    cancel.cancel();
}

#[tokio::test]
async fn stale_stamp_drain_transient_reacquires_on_fresh_budget() {
    let cancel_probe = Arc::new((Notify::new(), Notify::new(), AtomicU64::new(0)));
    let start_probe = Arc::new((Notify::new(), AtomicU64::new(0)));
    let probes = FakeProbeOptions {
        first_consumer_cancel_probe: Some(Arc::clone(&cancel_probe)),
        consumer_start_probe: Some(Arc::clone(&start_probe)),
        ..FakeProbeOptions::default()
    };
    let (mut master, leadership, metrics, endpoint_calls, consumer_calls, observability) =
        start_error_fixture_with_probes(
            ConsumerFault::ErrorOnCancel(transient_io_error()),
            1,
            probes,
        );
    leadership.arm_step_down_latch();

    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), METRICS_TEST_ROUTE.to_string());
    master.start(ctx).await.unwrap();

    // Consume the FIRST start notification (baseline delegate).
    assert!(
        await_notify(&start_probe.0).await,
        "initial delegate must enter start() within 5s"
    );
    let first = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("initial delegate must deliver an exchange within 5s")
        .expect("channel must stay open");
    assert_eq!(first.exchange.input.body.as_text(), Some("ok"));

    let baseline_consults = observability.consult_entries.load(Ordering::Relaxed);
    assert_eq!(consumer_calls.load(Ordering::SeqCst), 1);
    assert_eq!(endpoint_calls.load(Ordering::SeqCst), 1);

    // Epoch advance without a watch delivery: the retry tick's stale-stamp
    // detection dispatches StartedLeading. Its term-bump budget reset must
    // run BEFORE the drain (F1a): `drain_attempts == 0` proves it.
    leadership.leader_epoch().store(2, Ordering::Release);

    assert!(
        await_notify(&cancel_probe.0).await,
        "stale-stamp drain must cancel the delegate within 5s"
    );
    let drain_tag = cancel_probe.2.load(Ordering::Relaxed);
    assert_ne!(drain_tag, 0, "drain must happen in an armed tick arm");
    assert_eq!(
        observability.drain_tick.load(Ordering::Relaxed),
        drain_tag,
        "drain tick tag must match the tick arm that entered the drain"
    );
    assert_eq!(
        observability.drain_attempts.load(Ordering::Relaxed),
        0,
        "F1a: the term-bump budget reset must precede the drain"
    );
    assert_eq!(
        observability.consult_entries.load(Ordering::Relaxed),
        baseline_consults,
        "no consult may run while the drain is held"
    );
    assert_eq!(
        consumer_calls.load(Ordering::SeqCst),
        1,
        "no replacement create may run while the drain is held"
    );

    // Release the delegate so the drain returns Err(transient).
    cancel_probe.1.notify_one();

    // Consult boundary: the replacement consumer's `start()` entry. The
    // consult itself is counted BEFORE the retry verdict (and before the
    // create), so it is visible by the time the new delegate enters start().
    assert!(
        await_notify(&start_probe.0).await,
        "replacement delegate must enter start() within 5s"
    );
    assert!(
        observability.consult_entries.load(Ordering::Relaxed) > baseline_consults,
        "the same-tick acquisition consult must be entered"
    );
    assert_eq!(
        observability.consult_last_tick.load(Ordering::Relaxed),
        drain_tag,
        "the acquisition consult must run in the SAME tick arm as the failed drain"
    );
    assert_eq!(consumer_calls.load(Ordering::SeqCst), 2);
    let second = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("replacement delegate must deliver an exchange within 5s")
        .expect("channel must stay open");
    assert_eq!(second.exchange.input.body.as_text(), Some("ok"));
    assert_eq!(start_error_events(&metrics, "transient"), 1);
    assert_eq!(endpoint_calls.load(Ordering::SeqCst), 2);
    assert_eq!(create_error_events(&metrics, "transient"), 0);
    assert_eq!(create_error_events(&metrics, "permanent"), 0);

    // Shutdown trigger: cancel the route context (the replacement delegate
    // would otherwise run forever; releasing the ack latch does not stop
    // it), then drive the shared exit-template tail to a clean Ok exit.
    cancel.cancel();
    assert!(
        await_notify(&leadership.step_down_entered()).await,
        "graceful tail must invoke lease step_down within 5s"
    );
    assert!(
        !master
            .leadership_task
            .as_ref()
            .expect("leadership task must be running")
            .is_finished(),
        "task must still be pending inside the latch-gated step_down"
    );
    leadership.release_step_down().notify_one();
    assert!(
        await_notify(&leadership.ack_notify()).await,
        "step_down release must be acknowledged within 5s"
    );
    let proxy = master
        .background_task_handle()
        .expect("leadership task proxy must exist");
    let proxy_outcome = timeout(Duration::from_secs(5), proxy)
        .await
        .expect("proxy completion: leadership task must finish within 5s")
        .expect("leadership task proxy must not panic");
    proxy_outcome.expect("clean cancellation exit must report Ok to the proxy");
    master
        .stop()
        .await
        .expect("stop() must return Ok on a clean cancellation exit");
    assert_eq!(leadership.step_down_acks(), 1);
}

#[tokio::test]
async fn shutdown_during_drain_cancellation_wins_no_replacement() {
    let cancel_probe = Arc::new((Notify::new(), Notify::new(), AtomicU64::new(0)));
    let start_probe = Arc::new((Notify::new(), AtomicU64::new(0)));
    let probes = FakeProbeOptions {
        first_consumer_cancel_probe: Some(Arc::clone(&cancel_probe)),
        consumer_start_probe: Some(Arc::clone(&start_probe)),
        ..FakeProbeOptions::default()
    };
    let (mut master, leadership, metrics, endpoint_calls, consumer_calls, observability) =
        start_error_fixture_with_probes(
            ConsumerFault::ErrorOnCancel(transient_io_error()),
            30,
            probes,
        );
    leadership.arm_step_down_latch();

    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let cancel = CancellationToken::new();
    let ctx = ConsumerContext::new(tx, cancel.clone(), METRICS_TEST_ROUTE.to_string());
    master.start(ctx).await.unwrap();

    assert!(
        await_notify(&start_probe.0).await,
        "initial delegate must enter start() within 5s"
    );
    let first = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("initial delegate must deliver an exchange within 5s")
        .expect("channel must stay open");
    assert_eq!(first.exchange.input.body.as_text(), Some("ok"));

    let baseline_consults = observability.consult_entries.load(Ordering::Relaxed);

    // Epoch advance without a watch delivery: the tick-driven stale-stamp
    // dispatch begins its drain.
    leadership.leader_epoch().store(2, Ordering::Release);

    assert!(
        await_notify(&cancel_probe.0).await,
        "stale-stamp drain must cancel the delegate within 5s"
    );

    // Parent cancellation arrives while the drain is held; `stop()` is NOT
    // called yet, so only `parent_cancel` can win the classification gate.
    cancel.cancel();
    cancel_probe.1.notify_one();

    assert!(
        await_notify(&leadership.step_down_entered()).await,
        "graceful tail must invoke lease step_down within 5s"
    );
    assert!(
        !master
            .leadership_task
            .as_ref()
            .expect("leadership task must be running")
            .is_finished(),
        "task must still be pending inside the latch-gated step_down"
    );
    leadership.release_step_down().notify_one();
    assert!(
        await_notify(&leadership.ack_notify()).await,
        "step_down release must be acknowledged within 5s"
    );
    let proxy = master
        .background_task_handle()
        .expect("leadership task proxy must exist");
    let proxy_outcome = timeout(Duration::from_secs(5), proxy)
        .await
        .expect("proxy completion: leadership task must finish within 5s")
        .expect("leadership task proxy must not panic");
    proxy_outcome.expect("cancellation exit must report Ok to the proxy");
    master
        .stop()
        .await
        .expect("stop() must return Ok on a cancellation exit");

    assert_eq!(
        start_error_events(&metrics, "transient"),
        0,
        "cancellation at the post-teardown decision must suppress classification"
    );
    assert_eq!(
        endpoint_calls.load(Ordering::SeqCst),
        1,
        "no replacement endpoint create after cancellation wins"
    );
    assert_eq!(
        consumer_calls.load(Ordering::SeqCst),
        1,
        "no replacement consumer create after cancellation wins"
    );
    assert_eq!(
        observability.consult_entries.load(Ordering::Relaxed),
        baseline_consults,
        "no consult may be entered after cancellation wins"
    );
    assert_eq!(leadership.step_down_acks(), 1);
}
