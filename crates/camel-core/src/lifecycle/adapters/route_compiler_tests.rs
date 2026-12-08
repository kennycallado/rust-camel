use super::*;
use camel_api::SpanKindHint;
use camel_api::error_handler::{
    BoundaryKind, ExceptionDisposition, ExceptionPolicy, PolicyId, RetryOutcome, StepDisposition,
};
use camel_api::transaction::TransactionError;
use camel_api::transaction::TransactionOutcome;
use camel_api::{
    Body, BoxProcessorExt, CircuitBreakerConfig, Message,
    ORIGINAL_CONTENT_TYPE_INHERITED_EXTENSION, OriginalContentTypeInherited, OutcomePipeline,
    OutcomeSegment, PROPERTY_HTTP_CONTENT_TYPE_INHERITED, Value,
};
use camel_processor::RouteErrorHandler;
use camel_processor::error_handler::DefaultRouteErrorHandler;
use serde_json::json;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

fn make_test_exchange() -> Exchange {
    Exchange::new(Message::new("test"))
}

/// Test double for RouteErrorHandler that returns Continued disposition.
struct ContinuedHandler;

#[async_trait::async_trait]
impl RouteErrorHandler for ContinuedHandler {
    fn match_policy(&self, _: &CamelError) -> Option<PolicyId> {
        Some(PolicyId(0))
    }

    async fn retry_step(
        &self,
        _: Option<PolicyId>,
        _: &mut dyn camel_api::error_handler::RetryableStep,
        original: Exchange,
        error: CamelError,
    ) -> RetryOutcome {
        RetryOutcome::Exhausted {
            exchange: original,
            error,
            policy: Some(PolicyId(0)),
        }
    }

    async fn handle_step(
        &self,
        _: Option<PolicyId>,
        mut ex: Exchange,
        _: CamelError,
    ) -> Result<StepDisposition, CamelError> {
        ex.clear_error();
        Ok(StepDisposition::Continued(ex))
    }

    async fn handle_boundary(
        &self,
        _: BoundaryKind,
        ex: Exchange,
        _: CamelError,
    ) -> Result<Exchange, CamelError> {
        Ok(ex)
    }
}

/// Test double for RouteErrorHandler that returns Propagate disposition.
struct PropagateHandler;

#[async_trait::async_trait]
impl RouteErrorHandler for PropagateHandler {
    fn match_policy(&self, _: &CamelError) -> Option<PolicyId> {
        None
    }

    async fn retry_step(
        &self,
        _: Option<PolicyId>,
        _: &mut dyn camel_api::error_handler::RetryableStep,
        original: Exchange,
        error: CamelError,
    ) -> RetryOutcome {
        RetryOutcome::Exhausted {
            exchange: original,
            error,
            policy: None,
        }
    }

    async fn handle_step(
        &self,
        _: Option<PolicyId>,
        _ex: Exchange,
        error: CamelError,
    ) -> Result<StepDisposition, CamelError> {
        Ok(StepDisposition::Propagate(error))
    }

    async fn handle_boundary(
        &self,
        _: BoundaryKind,
        ex: Exchange,
        _: CamelError,
    ) -> Result<Exchange, CamelError> {
        Ok(ex)
    }
}

/// A service that returns `Pending` on the first `poll_ready`, then `Ready`.
#[derive(Clone)]
struct DelayedReadyService {
    ready: Arc<AtomicBool>,
}

impl Service<Exchange> for DelayedReadyService {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        if self.ready.fetch_or(true, Ordering::SeqCst) {
            Poll::Ready(Ok(()))
        } else {
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }

    fn call(&mut self, ex: Exchange) -> Self::Future {
        Box::pin(async move { Ok(ex) })
    }
}

#[test]
fn test_pipeline_poll_ready_delegates_to_first_step() {
    let waker = futures::task::noop_waker();
    let mut cx = Context::from_waker(&waker);

    let inner = DelayedReadyService {
        ready: Arc::new(AtomicBool::new(false)),
    };
    let boxed = BoxProcessor::new(inner);
    let mut pipeline = SequentialPipeline {
        steps: SharedSnapshot(Arc::from(vec![CompiledStep::Process {
            kind_hint: SpanKindHint::Internal,
            processor: boxed,
            body_contract: None,
            lifecycle: None,
            label: None,
            to_uri: None,
        }])),
        handler: None,
        ctx: PipelineRuntimeCtx::compile_time(),
    };

    let first = pipeline.poll_ready(&mut cx);
    assert!(first.is_pending(), "expected Pending on first poll_ready");

    let second = pipeline.poll_ready(&mut cx);
    assert!(second.is_ready(), "expected Ready on second poll_ready");
}

#[test]
fn test_pipeline_poll_ready_with_empty_steps() {
    let waker = futures::task::noop_waker();
    let mut cx = Context::from_waker(&waker);

    let mut pipeline = SequentialPipeline {
        steps: SharedSnapshot(Arc::from(vec![])),
        handler: None,
        ctx: PipelineRuntimeCtx::compile_time(),
    };
    let result = pipeline.poll_ready(&mut cx);
    assert!(result.is_ready(), "expected Ready for empty pipeline");
}

#[tokio::test]
async fn test_pipeline_stop_returns_ok_with_exchange() {
    let stop_step = CompiledStep::Stop;
    let after_called = Arc::new(AtomicBool::new(false));
    let after_called_clone = after_called.clone();
    let after_step = CompiledStep::Process {
        kind_hint: SpanKindHint::Internal,
        processor: BoxProcessor::from_fn(move |ex| {
            after_called_clone.store(true, Ordering::SeqCst);
            Box::pin(async move { Ok(ex) })
        }),
        body_contract: None,
        lifecycle: None,
        label: None,
        to_uri: None,
    };

    let mut pipeline = SequentialPipeline {
        steps: SharedSnapshot(Arc::from(vec![stop_step, after_step])),
        handler: None,
        ctx: PipelineRuntimeCtx::compile_time(),
    };

    let ex = Exchange::new(camel_api::Message::new("hello"));
    let result = pipeline.call(ex).await;
    // Pipeline-level result is Ok(ex) — Stop arrives as success (ADR-0024).
    assert!(result.is_ok(), "expected Ok, got: {:?}", result);
    assert_eq!(result.unwrap().input.body.as_text(), Some("hello"));
    assert!(
        !after_called.load(Ordering::SeqCst),
        "step after stop should not be called"
    );
}

#[tokio::test]
async fn test_run_steps_stop_produces_pipeline_outcome_stopped() {
    use camel_api::PipelineOutcome;
    // A two-step pipeline where the first step is a Stop marker.
    let steps = vec![
        CompiledStep::Stop,
        CompiledStep::Process {
            kind_hint: SpanKindHint::Internal,
            processor: BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) })),
            body_contract: None,
            lifecycle: None,
            label: None,
            to_uri: None,
        },
    ];
    let ex = Exchange::new(camel_api::Message::new("payload"));
    let outcome = run_steps(
        SharedSnapshot(Arc::from(steps)),
        ex,
        None,
        false,
        "",
        &PipelineRuntimeCtx::compile_time(),
    )
    .await;
    match outcome {
        PipelineOutcome::Stopped(returned) => {
            assert_eq!(returned.input.body.as_text(), Some("payload"));
        }
        other => panic!(
            "expected PipelineOutcome::Stopped, got {:?}",
            other.is_success()
        ),
    }
}

#[tokio::test]
async fn test_run_steps_stop_bypasses_error_handler() {
    use camel_api::PipelineOutcome;
    use camel_api::error_handler::{BoundaryKind, PolicyId, RetryOutcome, StepDisposition};
    use camel_processor::RouteErrorHandler;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let handler_invocations = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&handler_invocations);

    // Handler that records every call. NONE of its methods should be invoked for Stop.
    struct RecordingHandler {
        counter: Arc<AtomicUsize>,
    }
    #[async_trait::async_trait]
    impl RouteErrorHandler for RecordingHandler {
        fn match_policy(&self, _err: &CamelError) -> Option<PolicyId> {
            self.counter.fetch_add(1, Ordering::SeqCst);
            None
        }
        async fn retry_step(
            &self,
            _policy: Option<PolicyId>,
            _step: &mut dyn camel_api::error_handler::RetryableStep,
            _original: Exchange,
            _error: CamelError,
        ) -> RetryOutcome {
            self.counter.fetch_add(1, Ordering::SeqCst);
            unreachable!("retry_step must not be called for CompiledStep::Stop")
        }
        async fn handle_step(
            &self,
            _policy: Option<PolicyId>,
            _exchange: Exchange,
            _error: CamelError,
        ) -> Result<StepDisposition, CamelError> {
            self.counter.fetch_add(1, Ordering::SeqCst);
            unreachable!("handle_step must not be called for CompiledStep::Stop")
        }
        async fn handle_boundary(
            &self,
            _kind: BoundaryKind,
            _exchange: Exchange,
            _error: CamelError,
        ) -> Result<Exchange, CamelError> {
            self.counter.fetch_add(1, Ordering::SeqCst);
            unreachable!("handle_boundary must not be called for CompiledStep::Stop")
        }
    }

    let steps = vec![CompiledStep::Stop];
    let ex = Exchange::new(camel_api::Message::new("payload"));
    let outcome = run_steps(
        SharedSnapshot(Arc::from(steps)),
        ex,
        Some(Arc::new(RecordingHandler { counter })),
        false,
        "",
        &PipelineRuntimeCtx::compile_time(),
    )
    .await;

    assert!(matches!(outcome, PipelineOutcome::Stopped(_)));
    assert_eq!(
        handler_invocations.load(Ordering::SeqCst),
        0,
        "error handler MUST NOT be invoked for CompiledStep::Stop"
    );
}

#[tokio::test]
async fn test_compose_traced_pipeline_disabled() {
    let pipeline = compose_traced_pipeline(
        vec![],
        "test-route",
        false,
        DetailLevel::Minimal,
        None,
        None,
        PipelineRuntimeCtx::compile_time(),
    );
    let ex = Exchange::new(camel_api::Message::new("hello"));
    let result = tower::ServiceExt::oneshot(pipeline, ex).await;
    assert!(result.is_ok());
}

#[tokio::test]
async fn test_compose_traced_pipeline_enabled() {
    let step = BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) }));
    let pipeline = compose_traced_pipeline(
        vec![CompiledStep::Process {
            kind_hint: SpanKindHint::Internal,
            processor: step,
            body_contract: None,
            lifecycle: None,
            label: None,
            to_uri: None,
        }],
        "test-route",
        true,
        DetailLevel::Minimal,
        None,
        None,
        PipelineRuntimeCtx::compile_time(),
    );
    let ex = Exchange::new(camel_api::Message::new("hello"));
    let result = tower::ServiceExt::oneshot(pipeline, ex).await;
    assert!(result.is_ok());
}

/// TracedPipeline route-root-span tests (trace-model-tree T1.3).
///
/// Span-exporting tests use `span_test_util`: ONE global in-memory provider
/// per test binary, test bodies serialized by a process-wide mutex, spans
/// filtered by the trace id each test set up itself.
#[path = "route_compiler_span_tests.rs"]
mod traced_pipeline_span_tests;
#[tokio::test]
async fn test_compose_pipeline_with_contracts_coerces_before_inner_processor() {
    let seen_body = Arc::new(Mutex::new(None::<Body>));
    let seen_body_clone = Arc::clone(&seen_body);

    let inner = BoxProcessor::from_fn(move |ex: Exchange| {
        let seen_body_clone = Arc::clone(&seen_body_clone);
        Box::pin(async move {
            *seen_body_clone.lock().expect("lock seen body") = Some(ex.input.body.clone());
            Ok(ex)
        })
    });

    let pipeline = compose_pipeline_with_contracts(
        vec![CompiledStep::Process {
            kind_hint: SpanKindHint::Internal,
            processor: inner,
            body_contract: Some(camel_api::BodyType::Text),
            lifecycle: None,
            label: None,
            to_uri: None,
        }],
        None,
        PipelineRuntimeCtx::compile_time(),
    );

    let mut ex = Exchange::new(Message::default());
    ex.input.body = Body::Json(json!("hello"));

    let result = tower::ServiceExt::oneshot(pipeline, ex).await;
    assert!(result.is_ok());

    let observed = seen_body.lock().expect("lock seen body").clone();
    assert_eq!(observed, Some(Body::Text("hello".to_string())));
}

#[tokio::test]
async fn test_run_steps_continued_skips_failed_step() {
    let step1 = CompiledStep::Process {
        kind_hint: SpanKindHint::Internal,
        processor: BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) })),
        body_contract: None,
        lifecycle: None,
        label: None,
        to_uri: None,
    };
    let step2 = CompiledStep::Process {
        kind_hint: SpanKindHint::Internal,
        processor: BoxProcessor::from_fn(|_ex| {
            Box::pin(async { Err(CamelError::ProcessorError("boom".into())) })
        }),
        body_contract: None,
        lifecycle: None,
        label: None,
        to_uri: None,
    };
    let step3_hit = Arc::new(AtomicBool::new(false));
    let hit = step3_hit.clone();
    let step3 = CompiledStep::Process {
        kind_hint: SpanKindHint::Internal,
        processor: BoxProcessor::from_fn(move |ex| {
            let hit = hit.clone();
            Box::pin(async move {
                hit.store(true, Ordering::SeqCst);
                Ok(ex)
            })
        }),
        body_contract: None,
        lifecycle: None,
        label: None,
        to_uri: None,
    };

    let handler: Arc<dyn RouteErrorHandler> = Arc::new(ContinuedHandler);
    let outcome = run_steps(
        SharedSnapshot(Arc::from([step1, step2, step3])),
        make_test_exchange(),
        Some(handler),
        false,
        "",
        &PipelineRuntimeCtx::compile_time(),
    )
    .await;
    assert!(
        matches!(outcome, PipelineOutcome::Completed(_)),
        "expected Completed, got: {:?}",
        outcome.is_success()
    );
    assert!(
        step3_hit.load(Ordering::SeqCst),
        "step 3 should have executed after continued"
    );
}

/// rc-ntpof pinning test: when the policy delegate (handled_by producer)
/// fails, `handle_step` returns `Propagate(original)` — run_steps MUST map
/// that to `PipelineOutcome::Failed` carrying the ORIGINAL error, never
/// `Completed`.
#[tokio::test]
async fn propagate_disposition_maps_to_failed_outcome() {
    let policy = ExceptionPolicy {
        matches: Arc::new(|_| true),
        retry: None,
        handled_by: None,
        on_steps: None,
        disposition: ExceptionDisposition::Handled,
    };
    let failing_delegate = BoxProcessor::from_fn(|_| {
        Box::pin(async { Err(CamelError::ProcessorError("delegate-broken".into())) })
    });
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(DefaultRouteErrorHandler::new(
        None,
        vec![(policy, Some(failing_delegate))],
    ));
    let steps = vec![CompiledStep::Process {
        kind_hint: SpanKindHint::Internal,
        processor: BoxProcessor::from_fn(|_ex| {
            Box::pin(async { Err(CamelError::ProcessorError("original-err".into())) })
        }),
        body_contract: None,
        lifecycle: None,
        label: None,
        to_uri: None,
    }];
    let outcome = run_steps(
        SharedSnapshot(Arc::from(steps)),
        make_test_exchange(),
        Some(handler),
        false,
        "",
        &PipelineRuntimeCtx::compile_time(),
    )
    .await;
    match outcome {
        PipelineOutcome::Failed(err) => assert!(
            matches!(&err, CamelError::ProcessorError(m) if m == "original-err"),
            "pipeline must fail with the ORIGINAL error, got: {err:?}"
        ),
        other => panic!(
            "expected PipelineOutcome::Failed, got: {:?}",
            other.is_success()
        ),
    }
}

#[tokio::test]
async fn test_run_steps_failed_without_handler_returns_failed() {
    // Optimized path: a failing step + handler=None → short-circuit to
    // PipelineOutcome::Failed without attempting retry/recovery.
    let steps = vec![CompiledStep::Process {
        kind_hint: SpanKindHint::Internal,
        processor: BoxProcessor::from_fn(|_ex| {
            Box::pin(async { Err(CamelError::ProcessorError("boom".into())) })
        }),
        body_contract: None,
        lifecycle: None,
        label: None,
        to_uri: None,
    }];
    let ex = Exchange::new(camel_api::Message::new("payload"));
    let outcome = run_steps(
        SharedSnapshot(Arc::from(steps)),
        ex,
        None,
        false,
        "",
        &PipelineRuntimeCtx::compile_time(),
    )
    .await;
    match outcome {
        PipelineOutcome::Failed(err) => {
            assert!(
                matches!(&err, CamelError::ProcessorError(msg) if msg == "boom"),
                "expected ProcessorError('boom'), got {:?}",
                err
            );
        }
        other => panic!(
            "expected PipelineOutcome::Failed, got: {:?}",
            other.is_success()
        ),
    }
}

// ── RouteChannelService tests ─────────────────────────────────────────

#[tokio::test]
async fn test_route_channel_pipeline_propagate_returns_err() {
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(PropagateHandler);
    let failing_step = BoxProcessor::from_fn(|_ex| {
        Box::pin(async { Err(CamelError::ProcessorError("step boom".into())) })
    });
    let pipeline = compose_pipeline_with_handler(
        vec![CompiledStep::Process {
            kind_hint: SpanKindHint::Internal,
            processor: failing_step,
            body_contract: None,
            lifecycle: None,
            label: None,
            to_uri: None,
        }],
        Some(handler.clone()),
        PipelineRuntimeCtx::compile_time(),
    );
    let channel = RouteChannelService::new(handler.clone(), None, None, pipeline, false);
    let mut svc = BoxProcessor::new(channel);
    let result = svc.ready().await.unwrap().call(make_test_exchange()).await;
    assert!(result.is_err(), "Propagate should return Err");
}

#[tokio::test]
async fn test_route_channel_security_error_calls_boundary() {
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(PropagateHandler);
    let deny_all = BoxProcessor::from_fn(|_ex| {
        Box::pin(async { Err(CamelError::Unauthorized("denied".into())) })
    });
    let pipeline = compose_pipeline_with_handler(
        vec![],
        Some(handler.clone()),
        PipelineRuntimeCtx::compile_time(),
    );
    let channel = RouteChannelService::new(handler.clone(), Some(deny_all), None, pipeline, false);
    let mut svc = BoxProcessor::new(channel);
    let result = svc.ready().await.unwrap().call(make_test_exchange()).await;
    assert!(
        result.is_ok(),
        "boundary errors should be absorbed by handler"
    );
}

#[tokio::test]
async fn test_route_channel_cb_reject_calls_boundary() {
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(PropagateHandler);
    let cb_gate = CircuitBreakerGate::new(
        CircuitBreakerConfig {
            failure_threshold: 1,
            open_duration: Duration::from_secs(60),
            success_threshold: 1,
            fallback: None,
        },
        Arc::from("test"),
        None,
    );
    cb_gate.after_result(&Err(CamelError::ProcessorError("force open".into())));
    let pipeline = compose_pipeline_with_handler(
        vec![],
        Some(handler.clone()),
        PipelineRuntimeCtx::compile_time(),
    );
    let channel = RouteChannelService::new(handler.clone(), None, Some(cb_gate), pipeline, false);
    let mut svc = BoxProcessor::new(channel);
    let result = svc.ready().await.unwrap().call(make_test_exchange()).await;
    assert!(
        result.is_ok(),
        "CB reject should call handle_boundary and return Ok"
    );
}

#[tokio::test]
async fn test_route_channel_cb_fallback_executes_fallback() {
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(PropagateHandler);
    let fallback = BoxProcessor::from_fn(|mut ex| {
        Box::pin(async move {
            ex.input.set_header("from_fallback", Value::Bool(true));
            Ok(ex)
        })
    });
    let cb_gate = CircuitBreakerGate::new(
        CircuitBreakerConfig {
            failure_threshold: 1,
            open_duration: Duration::from_secs(60),
            success_threshold: 1,
            fallback: Some(fallback),
        },
        Arc::from("test"),
        None,
    );
    cb_gate.after_result(&Err(CamelError::ProcessorError("force open".into())));
    let pipeline = compose_pipeline_with_handler(
        vec![],
        Some(handler.clone()),
        PipelineRuntimeCtx::compile_time(),
    );
    let channel = RouteChannelService::new(handler.clone(), None, Some(cb_gate), pipeline, false);
    let mut svc = BoxProcessor::new(channel);
    let result = svc.ready().await.unwrap().call(make_test_exchange()).await;
    assert!(result.is_ok(), "fallback should succeed");
    assert_eq!(
        result.unwrap().input.header("from_fallback"),
        Some(&Value::Bool(true)),
        "should have executed fallback processor",
    );
}

#[tokio::test]
async fn test_route_channel_cb_fallback_failure_calls_boundary() {
    // CRITICAL: fallback failure must go through handle_boundary, NOT raw Err to upstream.
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(PropagateHandler);
    let failing_fallback = BoxProcessor::from_fn(|_ex| {
        Box::pin(async { Err(CamelError::ProcessorError("fallback broken".into())) })
    });
    let cb_gate = CircuitBreakerGate::new(
        CircuitBreakerConfig {
            failure_threshold: 1,
            open_duration: Duration::from_secs(60),
            success_threshold: 1,
            fallback: Some(failing_fallback),
        },
        Arc::from("test"),
        None,
    );
    cb_gate.after_result(&Err(CamelError::ProcessorError("force open".into())));

    let pipeline = compose_pipeline_with_handler(
        vec![],
        Some(handler.clone()),
        PipelineRuntimeCtx::compile_time(),
    );
    let channel = RouteChannelService::new(handler.clone(), None, Some(cb_gate), pipeline, false);

    let mut svc = BoxProcessor::new(channel);
    let result = svc.ready().await.unwrap().call(make_test_exchange()).await;
    // PropagateHandler.handle_boundary returns Ok(ex) — so fallback failure is absorbed
    assert!(
        result.is_ok(),
        "fallback failure should go through handle_boundary, not raw Err"
    );
}

#[tokio::test]
async fn test_route_channel_cb_counts_stopped_as_success() {
    // ADR-0024 §3.5: PipelineOutcome::Stopped translates to Ok(ex) at the
    // Tower boundary. RouteChannelService::call invokes cb.after_result(&result)
    // where result = Ok(ex) for Stop. The CB must NOT trip.
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(PropagateHandler);
    let cb_gate = CircuitBreakerGate::new(
        CircuitBreakerConfig {
            failure_threshold: 2,
            open_duration: Duration::from_secs(60),
            success_threshold: 1,
            fallback: None,
        },
        Arc::from("test"),
        None,
    );
    let cb_clone = cb_gate.clone();

    // Pipeline emits Stop as the only step — top-level maps Stop to Ok(ex).
    let pipeline = compose_pipeline_with_handler(
        vec![CompiledStep::Stop],
        None,
        PipelineRuntimeCtx::compile_time(),
    );

    let channel = RouteChannelService::new(handler, None, Some(cb_gate), pipeline, false);

    // Two Stop invocations — would trip a 2-failure CB if Stop counted as failure.
    let ex1 = Exchange::new(camel_api::Message::new("a"));
    let ex2 = Exchange::new(camel_api::Message::new("b"));
    let r1 = tower::ServiceExt::oneshot(channel.clone(), ex1).await;
    let r2 = tower::ServiceExt::oneshot(channel, ex2).await;
    assert!(r1.is_ok(), "Stop must arrive as Ok via RouteChannelService");
    assert!(r2.is_ok(), "Stop must arrive as Ok via RouteChannelService");

    // CB must still be in Allow state — Stop counted as success.
    assert!(
        matches!(cb_clone.before_call(), CircuitBreakerDecision::Allow),
        "CB should count Stop as success"
    );
}

// ── use_original_message full-path integration test (N5) ──

#[tokio::test]
async fn test_use_original_message_stash_survives_full_route_channel() {
    // Full path: RouteChannelService stashes original message, pipeline mutates
    // then fails, DefaultRouteErrorHandler restores before DLC.
    use std::sync::Mutex;

    let dlc_received = Arc::new(Mutex::new(None::<Exchange>));
    let dlc_received_clone = Arc::clone(&dlc_received);
    let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
        let r = Arc::clone(&dlc_received_clone);
        Box::pin(async move {
            *r.lock().unwrap() = Some(ex.clone());
            Ok(ex)
        })
    });

    let mut handler = DefaultRouteErrorHandler::new(Some(dlc), vec![]);
    handler.use_original_message = true;
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(handler);

    // Pipeline: step that mutates body, then step that fails.
    let mutating_step = BoxProcessor::from_fn(|mut ex: Exchange| {
        Box::pin(async move {
            ex.input.body = Body::Bytes("mutated".into());
            Ok(ex)
        })
    });
    let failing_step = BoxProcessor::from_fn(|_ex: Exchange| {
        Box::pin(async { Err::<Exchange, CamelError>(CamelError::ProcessorError("boom".into())) })
    });

    let pipeline = compose_pipeline_with_handler(
        vec![
            CompiledStep::Process {
                kind_hint: SpanKindHint::Internal,
                processor: mutating_step,
                body_contract: None,
                lifecycle: None,
                label: None,
                to_uri: None,
            },
            CompiledStep::Process {
                kind_hint: SpanKindHint::Internal,
                processor: failing_step,
                body_contract: None,
                lifecycle: None,
                label: None,
                to_uri: None,
            },
        ],
        Some(handler.clone()),
        PipelineRuntimeCtx::compile_time(),
    );

    let channel = RouteChannelService::new(handler, None, None, pipeline, true);

    let ex = Exchange::new(Message::new("original-body"));
    let result = tower::ServiceExt::oneshot(channel, ex).await;

    // Pipeline error should propagate (no policy configured, no on_steps, disposition=Propagate).
    assert!(
        result.is_err(),
        "RouteChannelService should propagate error when no policy matches"
    );

    // But the DLC must have been called with the ORIGINAL body (pre-mutation).
    let received = dlc_received
        .lock()
        .unwrap()
        .take()
        .expect("DLC should have been called");
    let received_text = match &received.input.body {
        camel_api::Body::Text(s) => s.clone(),
        camel_api::Body::Bytes(b) => String::from_utf8_lossy(b).to_string(),
        camel_api::Body::Json(v) => v.to_string(),
        _ => String::new(),
    };
    assert_eq!(
        received_text, "original-body",
        "DLC should receive the pre-route original body, not the mutated version"
    );
}

#[tokio::test]
async fn test_use_original_message_wholesale_exchange_replacement() {
    // When a step returns a brand-new Exchange (not the original one), the stash
    // extension is LOST because extensions live on the original Exchange object.
    // This test documents the limitation: use_original_message only works when
    // steps mutate the existing Exchange in place.
    use std::sync::Mutex;

    let dlc_received = Arc::new(Mutex::new(None::<Exchange>));
    let dlc_received_clone = Arc::clone(&dlc_received);
    let dlc = BoxProcessor::from_fn(move |ex: Exchange| {
        let r = Arc::clone(&dlc_received_clone);
        Box::pin(async move {
            *r.lock().unwrap() = Some(ex.clone());
            Ok(ex)
        })
    });

    let mut handler = DefaultRouteErrorHandler::new(Some(dlc), vec![]);
    handler.use_original_message = true;
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(handler);

    // Step that returns a BRAND-NEW Exchange (wholesale replacement).
    let replace_step = BoxProcessor::from_fn(|_ex: Exchange| {
        Box::pin(async { Ok(Exchange::new(Message::new("new-body"))) })
    });
    let failing_step = BoxProcessor::from_fn(|_ex: Exchange| {
        Box::pin(async { Err::<Exchange, CamelError>(CamelError::ProcessorError("boom".into())) })
    });

    let pipeline = compose_pipeline_with_handler(
        vec![
            CompiledStep::Process {
                kind_hint: SpanKindHint::Internal,
                processor: replace_step,
                body_contract: None,
                lifecycle: None,
                label: None,
                to_uri: None,
            },
            CompiledStep::Process {
                kind_hint: SpanKindHint::Internal,
                processor: failing_step,
                body_contract: None,
                lifecycle: None,
                label: None,
                to_uri: None,
            },
        ],
        Some(handler.clone()),
        PipelineRuntimeCtx::compile_time(),
    );

    let channel = RouteChannelService::new(handler, None, None, pipeline, true);

    let ex = Exchange::new(Message::new("original-body"));
    let result = tower::ServiceExt::oneshot(channel, ex).await;

    // Error propagates (no policy configured).
    assert!(
        result.is_err(),
        "RouteChannelService should propagate error when no policy matches"
    );

    // Because the stash was on the original Exchange (now gone), the DLC gets
    // the new Exchange's body — not the original.
    let received = dlc_received
        .lock()
        .unwrap()
        .take()
        .expect("DLC should have been called");
    let received_text = match &received.input.body {
        camel_api::Body::Text(s) => s.clone(),
        camel_api::Body::Bytes(b) => String::from_utf8_lossy(b).to_string(),
        camel_api::Body::Json(v) => v.to_string(),
        _ => String::new(),
    };
    assert_eq!(
        received_text, "new-body",
        "When a step replaces the Exchange wholesale, use_original_message cannot \
         restore the pre-route Message — the stash lives on the original Exchange"
    );
}

// ── Route-entry Content-Type provenance capture (Task 3.2) ──
//
// `use_original_message` stashes the pre-route message AND a typed snapshot of
// the inherited Content-Type marker. Capture always replaces the snapshot so a
// nested route cannot inherit a stale value from its parent exchange; restore
// (Task 2.5) reads only that snapshot, never header presence.

#[tokio::test]
async fn route_entry_capture_sets_snapshot_when_marker_present() {
    let mut ex = Exchange::new(Message::new("body"));
    ex.set_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED, Value::Bool(true));

    let pipeline = compose_pipeline_with_handler(vec![], None, PipelineRuntimeCtx::compile_time());
    let channel = RouteChannelService::new(Arc::new(PropagateHandler), None, None, pipeline, true);

    let result = tower::ServiceExt::oneshot(channel, ex)
        .await
        .expect("pass-through channel must succeed");
    let snapshot = result
        .get_extension::<OriginalContentTypeInherited>(ORIGINAL_CONTENT_TYPE_INHERITED_EXTENSION)
        .expect("route entry must capture the inherited-marker snapshot");
    assert!(
        snapshot.0,
        "marker present at route entry must capture OriginalContentTypeInherited(true)"
    );
}

#[tokio::test]
async fn route_entry_capture_replaces_stale_snapshot_when_marker_absent() {
    // Simulates a nested route receiving an exchange that still carries the
    // parent's snapshot while the live marker has been cleared (the parent
    // wrote Content-Type, removing inherited provenance).
    let mut ex = Exchange::new(Message::new("body"));
    ex.set_extension(
        ORIGINAL_CONTENT_TYPE_INHERITED_EXTENSION,
        Arc::new(OriginalContentTypeInherited(true)),
    );
    assert!(
        ex.property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED).is_none(),
        "fixture must not carry the live marker"
    );

    let pipeline = compose_pipeline_with_handler(vec![], None, PipelineRuntimeCtx::compile_time());
    let channel = RouteChannelService::new(Arc::new(PropagateHandler), None, None, pipeline, true);

    let result = tower::ServiceExt::oneshot(channel, ex)
        .await
        .expect("pass-through channel must succeed");
    let snapshot = result
        .get_extension::<OriginalContentTypeInherited>(ORIGINAL_CONTENT_TYPE_INHERITED_EXTENSION)
        .expect("route entry must capture the inherited-marker snapshot");
    assert!(
        !snapshot.0,
        "marker absent at route entry must replace the stale snapshot with \
         OriginalContentTypeInherited(false)"
    );
}

#[tokio::test]
async fn nested_use_original_message_route_restores_route_set_header_without_resuppression() {
    // End-to-end regression (design.md:85): capture at route entry + restore in
    // the real error handler. Before capture landed, the nested route kept the
    // parent's stale `true` snapshot and the restored marker re-suppressed the
    // route-set Content-Type.
    let policy = ExceptionPolicy {
        matches: Arc::new(|_| true),
        retry: None,
        handled_by: None,
        on_steps: None,
        disposition: ExceptionDisposition::Handled,
    };
    let mut nested_handler = DefaultRouteErrorHandler::new(None, vec![(policy, None)]);
    nested_handler.use_original_message = true;
    let nested_handler: Arc<dyn RouteErrorHandler> = Arc::new(nested_handler);

    // Nested route body: overwrite the live input with its own message, then fail.
    let nested_replace = BoxProcessor::from_fn(|mut ex: Exchange| {
        Box::pin(async move {
            let mut msg = Message::new("nested-body");
            msg.set_header("Content-Type", Value::String("application/json".into()));
            ex.input = msg;
            Ok(ex)
        })
    });
    let nested_failing = BoxProcessor::from_fn(|_ex: Exchange| {
        Box::pin(async {
            Err::<Exchange, CamelError>(CamelError::ProcessorError("nested-boom".into()))
        })
    });
    let nested_pipeline = compose_pipeline_with_handler(
        vec![
            CompiledStep::Process {
                kind_hint: SpanKindHint::Internal,
                processor: nested_replace,
                body_contract: None,
                lifecycle: None,
                label: None,
                to_uri: None,
            },
            CompiledStep::Process {
                kind_hint: SpanKindHint::Internal,
                processor: nested_failing,
                body_contract: None,
                lifecycle: None,
                label: None,
                to_uri: None,
            },
        ],
        Some(nested_handler.clone()),
        PipelineRuntimeCtx::compile_time(),
    );
    let nested_channel =
        RouteChannelService::new(nested_handler, None, None, nested_pipeline, true);

    // Parent route: write Content-Type (clearing the live marker) and hand the
    // exchange to the nested route channel.
    let nested_for_step = nested_channel.clone();
    let parent_step = BoxProcessor::from_fn(move |mut ex: Exchange| {
        let nested = nested_for_step.clone();
        Box::pin(async move {
            ex.input
                .set_header("Content-Type", Value::String("application/json".into()));
            ex.remove_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED);
            tower::ServiceExt::oneshot(nested, ex).await
        })
    });
    let parent_pipeline = compose_pipeline_with_handler(
        vec![CompiledStep::Process {
            kind_hint: SpanKindHint::Internal,
            processor: parent_step,
            body_contract: None,
            lifecycle: None,
            label: None,
            to_uri: None,
        }],
        None,
        PipelineRuntimeCtx::compile_time(),
    );
    let parent_channel = RouteChannelService::new(
        Arc::new(PropagateHandler),
        None,
        None,
        parent_pipeline,
        true,
    );

    // Ingress: inherited Content-Type from the HTTP consumer.
    let mut ex = Exchange::new(Message::new("request-body"));
    ex.input
        .set_header("Content-Type", Value::String("text/plain".into()));
    ex.set_property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED, Value::Bool(true));

    let result = tower::ServiceExt::oneshot(parent_channel, ex)
        .await
        .expect("Handled disposition must return the restored exchange");

    // The nested error handler restored the nested route's pre-failure message,
    // which carries the header written by the parent route.
    assert_eq!(
        result.input.header("Content-Type").and_then(Value::as_str),
        Some("application/json"),
        "restored exchange must keep the route-set Content-Type"
    );
    assert!(
        result
            .property(PROPERTY_HTTP_CONTENT_TYPE_INHERITED)
            .is_none(),
        "live inherited marker must stay absent after restore — otherwise the \
         route-set Content-Type would be re-suppressed downstream"
    );
    let snapshot = result
        .get_extension::<OriginalContentTypeInherited>(ORIGINAL_CONTENT_TYPE_INHERITED_EXTENSION)
        .expect("nested route entry must capture the snapshot");
    assert!(
        !snapshot.0,
        "nested capture must replace the parent's stale true snapshot with false"
    );
}

// ── CamelStop drop signal tests ──
//
// Verifies that the CamelStop property is honored at all executor boundaries:
// - run_steps (Process mode: SamplingService, ThrottleSegment)
// - BoxProcessorSegment (legacy Tower processor wrapped as OutcomePipeline)
// - SequentialOutcomeSegment (defensive check after child Completed)

#[tokio::test]
async fn test_sampling_drop_stops_following_process_step() {
    // Route: sampling(period=2) → process(set captured=true)
    // Exchange 1 (counter=1, 1%2≠0): CamelStop=true → executor stops → "captured" NOT set
    // Exchange 2 (counter=2, 2%2=0): passes through → "captured" IS set
    use camel_api::PipelineOutcome;
    use camel_processor::SamplingService;

    let captured = Arc::new(AtomicBool::new(false));
    let captured1 = captured.clone();

    let steps = vec![
        CompiledStep::Process {
            kind_hint: SpanKindHint::Internal,
            processor: BoxProcessor::new(SamplingService::new(2)),
            body_contract: None,
            lifecycle: None,
            label: None,
            to_uri: None,
        },
        CompiledStep::Process {
            kind_hint: SpanKindHint::Internal,
            processor: BoxProcessor::from_fn(move |mut ex: Exchange| {
                let cap = captured1.clone();
                Box::pin(async move {
                    cap.store(true, Ordering::SeqCst);
                    ex.set_property("captured", Value::Bool(true));
                    Ok(ex)
                })
            }),
            body_contract: None,
            lifecycle: None,
            label: None,
            to_uri: None,
        },
    ];

    // Exchange 1 — should be stopped by sampling (counter=1, 1%2≠0)
    captured.store(false, Ordering::SeqCst);
    let ex1 = Exchange::new(Message::new("first"));
    let outcome1 = run_steps(
        SharedSnapshot(Arc::from(steps.clone())),
        ex1,
        None,
        false,
        "",
        &PipelineRuntimeCtx::compile_time(),
    )
    .await;
    match &outcome1 {
        PipelineOutcome::Stopped(returned) => {
            assert!(
                camel_api::is_camel_stop(returned),
                "dropped exchange must have CamelStop property set"
            );
            assert!(
                !captured.load(Ordering::SeqCst),
                "dropped exchange must NOT reach the step after sampling"
            );
        }
        other => panic!("exchange 1 should be Stopped, got {:?}", other),
    }

    // Exchange 2 — should pass through (counter=2, 2%2=0)
    captured.store(false, Ordering::SeqCst);
    let ex2 = Exchange::new(Message::new("second"));
    let outcome2 = run_steps(
        SharedSnapshot(Arc::from(steps.clone())),
        ex2,
        None,
        false,
        "",
        &PipelineRuntimeCtx::compile_time(),
    )
    .await;
    match &outcome2 {
        PipelineOutcome::Completed(returned) => {
            assert!(
                !camel_api::is_camel_stop(returned),
                "passing exchange must NOT have CamelStop"
            );
            assert!(
                captured.load(Ordering::SeqCst),
                "passing exchange MUST reach the step after sampling"
            );
        }
        other => panic!("exchange 2 should be Completed, got {:?}", other),
    }
}

#[tokio::test]
async fn test_sampling_drop_inside_box_processor_segment_stops_sibling() {
    // Verifies BoxProcessorSegment checks is_camel_stop after Tower call.
    // Segment sequence: [BoxProcessorSegment(SamplingService(period=2)), BoxProcessorSegment(marker)]
    use camel_api::{OutcomePipeline, PipelineOutcome};
    use camel_processor::SamplingService;

    let captured = Arc::new(AtomicBool::new(false));
    let captured1 = captured.clone();

    let sampling_seg = BoxProcessorSegment::new(BoxProcessor::new(SamplingService::new(2)));
    let marker_seg = BoxProcessorSegment::new(BoxProcessor::from_fn(move |mut ex: Exchange| {
        let cap = captured1.clone();
        Box::pin(async move {
            cap.store(true, Ordering::SeqCst);
            ex.set_property("captured", Value::Bool(true));
            Ok(ex)
        })
    }));

    let children: Vec<Box<dyn OutcomePipeline>> =
        vec![Box::new(sampling_seg), Box::new(marker_seg)];
    let mut seq =
        crate::lifecycle::adapters::outcome_composition::SequentialOutcomeSegment::new(children);

    // Exchange 1 — should be stopped at sampling
    captured.store(false, Ordering::SeqCst);
    let ex1 = Exchange::new(Message::new("first"));
    let outcome1 = seq.run(ex1).await;
    match &outcome1 {
        PipelineOutcome::Stopped(returned) => {
            assert!(
                camel_api::is_camel_stop(returned),
                "dropped exchange must have CamelStop property set"
            );
            assert!(
                !captured.load(Ordering::SeqCst),
                "marker step must NOT execute after drop"
            );
        }
        other => panic!("exchange 1 should be Stopped, got {:?}", other),
    }
}

#[cfg(test)]
mod compose_outcome_segment_tests {
    use super::*;
    use camel_api::{Exchange, Message, PipelineOutcome};

    #[tokio::test]
    async fn compose_outcome_segment_with_empty_returns_identity_noop() {
        let mut seg = compose_outcome_segment(vec![]);
        let ex = Exchange::new(Message::new("hello"));
        let outcome = seg.run(ex).await;
        assert!(matches!(outcome, PipelineOutcome::Completed(_)));
    }
}

#[cfg(test)]
mod run_steps_segment_tests {
    use super::*;
    use camel_api::error_handler::PolicyId;
    use camel_api::{Exchange, Message, OutcomePipeline, OutcomeSegment, PipelineOutcome};
    use std::future::Future;
    use std::pin::Pin;

    #[derive(Clone)]
    struct StoppedSegment;

    impl OutcomePipeline for StoppedSegment {
        fn clone_box(&self) -> Box<dyn OutcomePipeline> {
            Box::new(StoppedSegment)
        }

        fn run<'a>(
            &'a mut self,
            mut exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            Box::pin(async move {
                exchange.input.body =
                    camel_api::Body::Bytes(b"mutated-before-stop".to_vec().into());
                PipelineOutcome::Stopped(exchange)
            })
        }
    }

    #[tokio::test]
    async fn run_steps_segment_stop_preserves_exchange_mutations() {
        let seg = OutcomeSegment::new(Box::new(StoppedSegment));
        let steps = vec![CompiledStep::Segment {
            segment: seg,
            body_contract: None,
            lifecycle: None,
            label: None,
        }];
        let ex = Exchange::new(Message::new("original"));
        let outcome = run_steps(
            SharedSnapshot(Arc::from(steps)),
            ex,
            None,
            false,
            "",
            &PipelineRuntimeCtx::compile_time(),
        )
        .await;
        match outcome {
            PipelineOutcome::Stopped(returned_ex) => {
                if let camel_api::Body::Bytes(b) = &returned_ex.input.body {
                    assert_eq!(
                        b.as_ref(),
                        b"mutated-before-stop",
                        "BUG: Stopped exchange dropped mutations from inside nested block"
                    );
                } else {
                    panic!("expected Bytes body, got {:?}", returned_ex.input.body);
                }
            }
            other => panic!("expected Stopped, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn run_steps_segment_failed_invokes_handler_retry() {
        #[derive(Clone)]
        struct FailSegment;
        impl OutcomePipeline for FailSegment {
            fn clone_box(&self) -> Box<dyn OutcomePipeline> {
                Box::new(FailSegment)
            }

            fn run<'a>(
                &'a mut self,
                _exchange: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                Box::pin(async move {
                    PipelineOutcome::Failed(CamelError::ProcessorError("fail".into()))
                })
            }
        }

        use camel_api::error_handler::BoundaryKind;
        struct FailThroughHandler;
        #[async_trait::async_trait]
        impl RouteErrorHandler for FailThroughHandler {
            fn match_policy(&self, _: &CamelError) -> Option<PolicyId> {
                None
            }
            async fn retry_step(
                &self,
                _: Option<PolicyId>,
                _: &mut dyn camel_api::error_handler::RetryableStep,
                original: Exchange,
                error: CamelError,
            ) -> RetryOutcome {
                RetryOutcome::Exhausted {
                    exchange: original,
                    error,
                    policy: None,
                }
            }
            async fn handle_step(
                &self,
                _: Option<PolicyId>,
                _ex: Exchange,
                error: CamelError,
            ) -> Result<StepDisposition, CamelError> {
                Ok(StepDisposition::Propagate(error))
            }
            async fn handle_boundary(
                &self,
                _: BoundaryKind,
                ex: Exchange,
                _: CamelError,
            ) -> Result<Exchange, CamelError> {
                Ok(ex)
            }
        }

        let handler: Arc<dyn RouteErrorHandler> = Arc::new(FailThroughHandler);
        let seg = OutcomeSegment::new(Box::new(FailSegment));
        let steps = vec![CompiledStep::Segment {
            segment: seg,
            body_contract: None,
            lifecycle: None,
            label: None,
        }];
        let ex = Exchange::new(Message::new("hello"));
        let outcome = run_steps(
            SharedSnapshot(Arc::from(steps)),
            ex,
            Some(handler),
            false,
            "",
            &PipelineRuntimeCtx::compile_time(),
        )
        .await;
        assert!(
            matches!(outcome, PipelineOutcome::Failed(_)),
            "expected Failed, got {:?}",
            outcome
        );
    }
}

#[cfg(test)]
mod body_coercing_segment_tests {
    use super::*;
    use camel_api::{BodyType, Exchange, Message, OutcomePipeline, PipelineOutcome};
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct SourceSegment {
        emitted: Arc<Mutex<Vec<u8>>>,
    }
    impl OutcomePipeline for SourceSegment {
        fn clone_box(&self) -> Box<dyn OutcomePipeline> {
            Box::new(self.clone())
        }
        fn run<'a>(
            &'a mut self,
            mut ex: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            let emitted = self.emitted.clone();
            Box::pin(async move {
                let bytes = match &ex.input.body {
                    camel_api::Body::Bytes(b) => b.as_ref().to_vec(),
                    _ => Vec::new(),
                };
                *emitted.lock().expect("emitted mutex not poisoned") = bytes.clone();
                ex.input.body =
                    camel_api::Body::Bytes([bytes, b"-coerced".to_vec()].concat().into());
                PipelineOutcome::Completed(ex)
            })
        }
    }

    #[tokio::test]
    async fn body_coercing_segment_runs_coercion_before_inner() {
        let emitted = Arc::new(Mutex::new(Vec::new()));
        let inner = SourceSegment {
            emitted: emitted.clone(),
        };
        let contract = BodyType::Bytes;
        let mut seg = BodyCoercingSegment::new(Box::new(inner), contract);
        let ex = Exchange::new(Message::new("payload"));
        let outcome = seg.run(ex).await;
        match outcome {
            PipelineOutcome::Completed(_) => {
                let received = emitted.lock().expect("emitted mutex not poisoned").clone();
                assert!(
                    !received.is_empty(),
                    "inner segment should have seen body bytes"
                );
            }
            other => panic!("expected Completed, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn body_coercing_segment_propagates_stopped() {
        #[derive(Clone)]
        struct StoppingSegment;
        impl OutcomePipeline for StoppingSegment {
            fn clone_box(&self) -> Box<dyn OutcomePipeline> {
                Box::new(StoppingSegment)
            }
            fn run<'a>(
                &'a mut self,
                ex: Exchange,
            ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
                Box::pin(async move { PipelineOutcome::Stopped(ex) })
            }
        }
        let mut seg = BodyCoercingSegment::new(Box::new(StoppingSegment), BodyType::Text);
        let ex = Exchange::new(Message::new("payload"));
        let outcome = seg.run(ex).await;
        assert!(matches!(outcome, PipelineOutcome::Stopped(_)));
    }
}

#[cfg(test)]
mod sequential_outcome_segment_tests {
    use super::*;
    use camel_api::{Exchange, Message, OutcomePipeline, PipelineOutcome};
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone)]
    struct Counter {
        n: Arc<AtomicUsize>,
        add: usize,
        order: Arc<Mutex<Vec<usize>>>,
    }

    impl OutcomePipeline for Counter {
        fn clone_box(&self) -> Box<dyn OutcomePipeline> {
            Box::new(self.clone())
        }
        fn run<'a>(
            &'a mut self,
            mut exchange: Exchange,
        ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
            let n = self.n.clone();
            let add = self.add;
            let order = self.order.clone();
            Box::pin(async move {
                n.fetch_add(add, Ordering::SeqCst);
                order.lock().expect("order mutex not poisoned").push(add);
                exchange.input.body = camel_api::Body::Bytes(
                    format!("count={}", n.load(Ordering::SeqCst))
                        .into_bytes()
                        .into(),
                );
                PipelineOutcome::Completed(exchange)
            })
        }
    }

    #[tokio::test]
    async fn sequential_outcome_segment_runs_children_in_order() {
        let n = Arc::new(AtomicUsize::new(0));
        let order = Arc::new(Mutex::new(Vec::new()));
        let children: Vec<Box<dyn OutcomePipeline>> = vec![
            Box::new(Counter {
                n: n.clone(),
                add: 1,
                order: order.clone(),
            }),
            Box::new(Counter {
                n: n.clone(),
                add: 10,
                order: order.clone(),
            }),
            Box::new(Counter {
                n: n.clone(),
                add: 100,
                order: order.clone(),
            }),
        ];
        let mut seg = camel_api::OutcomeSegment::new(Box::new(
            crate::lifecycle::adapters::outcome_composition::SequentialOutcomeSegment::new(
                children,
            ),
        ));
        let ex = Exchange::new(Message::new("start"));
        let outcome = seg.run(ex).await;
        assert!(matches!(outcome, PipelineOutcome::Completed(_)));
        assert_eq!(n.load(Ordering::SeqCst), 111);
        let recorded = order.lock().expect("order mutex not poisoned").clone();
        assert_eq!(
            recorded,
            vec![1, 10, 100],
            "children must execute in forward order; got {:?}",
            recorded
        );
    }
}

// ── B1 cancellation tests ──
//
// These tests were moved from crates/camel-core/tests/cancellation_between_steps.rs
// as part of fixing CANCEL_TOKEN visibility to pub(crate) — integration tests at
// `tests/` cannot access pub(crate) items.

#[cfg(test)]
mod cancellation_tests {
    use super::*;
    use tokio_util::sync::CancellationToken;

    fn pass_through() -> CompiledStep {
        CompiledStep::Process {
            kind_hint: SpanKindHint::Internal,
            processor: BoxProcessor::from_fn(|ex: Exchange| Box::pin(async move { Ok(ex) })),
            body_contract: None,
            lifecycle: None,
            label: None,
            to_uri: None,
        }
    }

    #[tokio::test]
    async fn cancelled_pipeline_returns_consumer_stopping() {
        let cancel = CancellationToken::new();
        let mut pipeline = compose_pipeline(
            (0..3).map(|_| pass_through()).collect(),
            PipelineRuntimeCtx::compile_time(),
        );
        cancel.cancel();
        // Wrap in CANCEL_TOKEN scope — simulates pipeline task.
        let result = CANCEL_TOKEN
            .scope(cancel, async {
                pipeline.call(Exchange::new(Message::new("hello"))).await
            })
            .await;
        assert!(
            matches!(result, Err(ref e) if matches!(e, CamelError::ConsumerStopping)),
            "expected ConsumerStopping, got: {result:?}"
        );
    }

    #[tokio::test]
    async fn cancel_mid_pipeline_stops_at_next_boundary() {
        let cancel = CancellationToken::new();
        let cancel_in_step = cancel.clone();

        let step1 = CompiledStep::Process {
            kind_hint: SpanKindHint::Internal,
            processor: BoxProcessor::from_fn(move |ex: Exchange| {
                let c = cancel_in_step.clone();
                Box::pin(async move {
                    c.cancel();
                    Ok(ex)
                })
            }),
            body_contract: None,
            lifecycle: None,
            label: None,
            to_uri: None,
        };

        let mut pipeline = compose_pipeline(
            vec![pass_through(), step1, pass_through()],
            PipelineRuntimeCtx::compile_time(),
        );
        let result = CANCEL_TOKEN
            .scope(cancel, async {
                pipeline.call(Exchange::new(Message::new("hello"))).await
            })
            .await;
        assert!(
            matches!(result, Err(ref e) if matches!(e, CamelError::ConsumerStopping)),
            "expected ConsumerStopping after mid-pipeline cancel, got: {result:?}"
        );
    }

    #[tokio::test]
    async fn no_cancel_token_skips_check() {
        // Without CANCEL_TOKEN scope, run_steps should NOT check cancellation.
        // Exchanges process normally even if a token somewhere is cancelled.
        let mut pipeline = compose_pipeline(
            (0..3).map(|_| pass_through()).collect(),
            PipelineRuntimeCtx::compile_time(),
        );
        // No CANCEL_TOKEN.scope wrapper — task-local absent.
        let result = pipeline.call(Exchange::new(Message::new("hello"))).await;
        assert!(
            result.is_ok(),
            "without task-local, exchange should complete normally, got: {result:?}"
        );
    }
}

/// Documents that SharedSnapshot is Send + Sync.
///
/// `CompiledStep` is `Send + Sync` by construction: `BoxProcessor` is
/// `BoxCloneSyncService`, so the standard `Arc` auto traits hold without
/// unsafe impls. The compile-time guard in the parent module asserts both
/// `CompiledStep: Send` and `CompiledStep: Sync`. This test pins the same
/// fact at the `SharedSnapshot` level.
#[test]
fn shared_snapshot_is_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SharedSnapshot>();
}

// ── Language evaluation failure metric (language-failure-observability 1.1) ──

/// Records `record_counter` calls as `name:k=v:...` in call order.
#[derive(Default)]
struct LanguageMetricRecorder {
    calls: Mutex<Vec<String>>,
}

impl LanguageMetricRecorder {
    /// Calls to the language evaluation-failure counter only (route
    /// disposition counters use the same `record_counter` surface).
    fn counter_calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|call| call.starts_with("language_eval_failures_total:"))
            .cloned()
            .collect()
    }

    /// Every `record_counter` call for the counter named `name` (any label
    /// set). `counter_calls()` stays pinned to the language counter. A counter
    /// recorded without labels keys as bare `name` (no colon), so the
    /// `"{name}:"` prefix does not match it.
    fn counter_calls_named(&self, name: &str) -> Vec<String> {
        let prefix = format!("{name}:");
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|call| call.starts_with(&prefix))
            .cloned()
            .collect()
    }
}

impl MetricsCollector for LanguageMetricRecorder {
    fn record_exchange_duration(&self, _route_id: &str, _duration: Duration) {}
    fn increment_errors(&self, _route_id: &str, _error_type: &str) {}
    fn increment_exchanges(&self, _route_id: &str) {}
    fn set_queue_depth(&self, _queue: &str, _depth: usize) {}
    fn record_circuit_breaker_change(&self, _route_id: &str, _from: &str, _to: &str) {}
    fn record_counter(&self, name: &str, _value: f64, labels: &[(&str, &str)]) {
        let mut key = String::from(name);
        for (k, v) in labels {
            key.push_str(&format!(":{k}={v}"));
        }
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(key);
    }
}

fn expression_failure(
    language: &str,
    route_id: &str,
    verb: &str,
    class: camel_api::ExpressionErrorClass,
) -> CamelError {
    CamelError::ExpressionFailed {
        language: language.into(),
        route_id: route_id.into(),
        step_id: format!("{verb}#0"),
        verb: verb.into(),
        class,
        position: None,
        conversion: None,
        cause: None,
    }
}

fn runtime_ctx(recorder: Arc<LanguageMetricRecorder>) -> PipelineRuntimeCtx {
    PipelineRuntimeCtx {
        metrics: recorder,
        route_id: "r1".into(),
    }
}

#[derive(Clone)]
struct FailingExpressionSegment {
    error: CamelError,
}

impl OutcomePipeline for FailingExpressionSegment {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }

    fn run<'a>(
        &'a mut self,
        _exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        let error = self.error.clone();
        Box::pin(async move { PipelineOutcome::Failed(error) })
    }
}

fn expression_failing_segment(segment_error: CamelError) -> CompiledStep {
    CompiledStep::Segment {
        segment: OutcomeSegment::new(Box::new(FailingExpressionSegment {
            error: segment_error,
        })),
        body_contract: None,
        lifecycle: None,
        label: Some("filter".into()),
    }
}

fn failing_expression_step(step_error: CamelError) -> CompiledStep {
    CompiledStep::Process {
        kind_hint: SpanKindHint::Internal,
        processor: BoxProcessor::from_fn(move |_ex| {
            let error = step_error.clone();
            Box::pin(async move { Err(error) })
        }),
        body_contract: None,
        lifecycle: None,
        label: None,
        to_uri: None,
    }
}

#[tokio::test]
async fn run_steps_emits_language_metric_for_segment_failure() {
    let recorder = Arc::new(LanguageMetricRecorder::default());
    let ctx = runtime_ctx(recorder.clone());
    let steps = vec![expression_failing_segment(expression_failure(
        "rhai",
        "r1",
        "filter",
        camel_api::ExpressionErrorClass::TypeMismatch,
    ))];

    let outcome = run_steps(
        SharedSnapshot(Arc::from(steps)),
        Exchange::new(Message::new("x")),
        None,
        false,
        "r1",
        &ctx,
    )
    .await;

    assert!(matches!(outcome, PipelineOutcome::Failed(_)));
    assert_eq!(
        recorder.counter_calls(),
        vec![
            "language_eval_failures_total:language=rhai:route=r1:verb=filter:class=type-mismatch"
                .to_string()
        ]
    );
}

#[tokio::test]
async fn run_steps_does_not_emit_for_foreign_route_failure() {
    let recorder = Arc::new(LanguageMetricRecorder::default());
    let ctx = runtime_ctx(recorder.clone());
    let steps = vec![expression_failing_segment(expression_failure(
        "rhai",
        "sub",
        "filter",
        camel_api::ExpressionErrorClass::TypeMismatch,
    ))];

    let outcome = run_steps(
        SharedSnapshot(Arc::from(steps)),
        Exchange::new(Message::new("x")),
        None,
        false,
        "r1",
        &ctx,
    )
    .await;

    assert!(matches!(outcome, PipelineOutcome::Failed(_)));
    assert!(
        recorder.counter_calls().is_empty(),
        "sub-route failures must not be double-counted by the outer route"
    );
}

/// Error handler that exhausts without retrying, then handles the failure so
/// the exchange continues.
struct RecoveredExpressionHandler;

#[async_trait::async_trait]
impl RouteErrorHandler for RecoveredExpressionHandler {
    fn match_policy(&self, _: &CamelError) -> Option<PolicyId> {
        Some(PolicyId(0))
    }

    async fn retry_step(
        &self,
        _: Option<PolicyId>,
        _: &mut dyn camel_api::error_handler::RetryableStep,
        original: Exchange,
        error: CamelError,
    ) -> RetryOutcome {
        RetryOutcome::Exhausted {
            exchange: original,
            error,
            policy: Some(PolicyId(0)),
        }
    }

    async fn handle_step(
        &self,
        _: Option<PolicyId>,
        ex: Exchange,
        _: CamelError,
    ) -> Result<StepDisposition, CamelError> {
        Ok(StepDisposition::Handled(ex))
    }

    async fn handle_boundary(
        &self,
        _: BoundaryKind,
        ex: Exchange,
        _: CamelError,
    ) -> Result<Exchange, CamelError> {
        Ok(ex)
    }
}

#[tokio::test]
async fn run_steps_emits_once_for_handler_recovered_failure() {
    let recorder = Arc::new(LanguageMetricRecorder::default());
    let ctx = runtime_ctx(recorder.clone());
    let steps = vec![failing_expression_step(expression_failure(
        "rhai",
        "r1",
        "set_property",
        camel_api::ExpressionErrorClass::Arithmetic,
    ))];
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(RecoveredExpressionHandler);

    let outcome = run_steps(
        SharedSnapshot(Arc::from(steps)),
        Exchange::new(Message::new("x")),
        Some(handler),
        false,
        "r1",
        &ctx,
    )
    .await;

    assert!(matches!(outcome, PipelineOutcome::Completed(_)));
    assert_eq!(
        recorder.counter_calls().len(),
        1,
        "a handler-recovered failure counts exactly once"
    );
}

/// Error handler that invokes the failing step twice before exhausting the
/// retry sequence, then propagates the original error.
struct RetriedExpressionHandler;

#[async_trait::async_trait]
impl RouteErrorHandler for RetriedExpressionHandler {
    fn match_policy(&self, _: &CamelError) -> Option<PolicyId> {
        Some(PolicyId(0))
    }

    async fn retry_step(
        &self,
        _: Option<PolicyId>,
        step: &mut dyn camel_api::error_handler::RetryableStep,
        original: Exchange,
        error: CamelError,
    ) -> RetryOutcome {
        let _ = step.invoke(original.clone()).await;
        let _ = step.invoke(original.clone()).await;
        RetryOutcome::Exhausted {
            exchange: original,
            error,
            policy: Some(PolicyId(0)),
        }
    }

    async fn handle_step(
        &self,
        _: Option<PolicyId>,
        _ex: Exchange,
        error: CamelError,
    ) -> Result<StepDisposition, CamelError> {
        Ok(StepDisposition::Propagate(error))
    }

    async fn handle_boundary(
        &self,
        _: BoundaryKind,
        ex: Exchange,
        _: CamelError,
    ) -> Result<Exchange, CamelError> {
        Ok(ex)
    }
}

#[tokio::test]
async fn run_steps_emits_once_for_retried_failure() {
    let recorder = Arc::new(LanguageMetricRecorder::default());
    let ctx = runtime_ctx(recorder.clone());
    let steps = vec![failing_expression_step(expression_failure(
        "rhai",
        "r1",
        "set_property",
        camel_api::ExpressionErrorClass::Arithmetic,
    ))];
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(RetriedExpressionHandler);

    let outcome = run_steps(
        SharedSnapshot(Arc::from(steps)),
        Exchange::new(Message::new("x")),
        Some(handler),
        false,
        "r1",
        &ctx,
    )
    .await;

    assert!(matches!(outcome, PipelineOutcome::Failed(_)));
    assert_eq!(
        recorder.counter_calls().len(),
        1,
        "a retried failure counts once, not once per attempt"
    );
}

/// Language-value-boundary (task 1.6): route-level error propagation for
/// fallible language carriers. A failing rhai evaluation must fail the step
/// as `CamelError::ExpressionFailed` carrying the compile-time metadata
/// (route id, step id, verb) — never silently drop the exchange or default
/// the value.
///
/// Property/header "not written" observability: `PipelineOutcome::Failed`
/// drops the exchange, so the set-nothing contract is pinned one layer down
/// (camel-processor `dynamic_set_property_error_sets_nothing`); here we pin
/// that the pipeline fails at the evaluating step and later steps never run.
#[cfg(all(test, feature = "lang-rhai"))]
mod expression_error_tests {
    use super::*;
    use crate::lifecycle::adapters::route_controller::SharedLanguageRegistry;
    use crate::lifecycle::adapters::step_resolution::{FunctionStagingMode, resolve_steps};
    use crate::lifecycle::application::route_definition::{
        BuilderStep, LanguageExpressionDef, ValueSourceDef,
    };
    use crate::shared::components::domain::Registry;
    use camel_api::OpaqueProcessor;
    use camel_api::PipelineOutcome;
    use camel_api::ProducerContext;
    use camel_bean::BeanRegistry;
    use camel_component_api::test_support::NoopRuntimeObservability;
    use camel_component_api::{ComponentContext, RuntimeObservability};
    use camel_language_api::Language;
    use camel_processor::aggregator::LanguageEntry;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Component context resolving only the `direct` scheme, so the
    /// `to: direct:b` leg of the test routes compiles.
    struct DirectOnlyComponentContext;

    impl ComponentContext for DirectOnlyComponentContext {
        fn resolve_component(
            &self,
            scheme: &str,
        ) -> Option<Arc<dyn camel_component_api::Component>> {
            if scheme == "direct" {
                Some(Arc::new(camel_component_direct::DirectComponent::new()))
            } else {
                None
            }
        }
        fn resolve_language(&self, _name: &str) -> Option<Arc<dyn Language>> {
            None
        }
        fn metrics(&self) -> Arc<dyn camel_api::MetricsCollector> {
            Arc::new(camel_api::NoOpMetrics)
        }
        fn platform_service(&self) -> Arc<dyn camel_api::PlatformService> {
            Arc::new(camel_api::NoopPlatformService::default())
        }
        fn register_route_health_check(
            &self,
            _route_id: &str,
            _check: Arc<dyn camel_api::AsyncHealthCheck>,
        ) {
        }
        fn unregister_route_health_check(&self, _route_id: &str) {}
    }

    fn languages_with_rhai() -> SharedLanguageRegistry {
        let mut map: HashMap<String, LanguageEntry> = HashMap::new();
        map.insert(
            "rhai".to_string(),
            LanguageEntry::registered(Arc::new(camel_language_rhai::RhaiLanguage::new())),
        );
        Arc::new(Mutex::new(map))
    }

    /// Compile `steps` against a route id of `r1` and run one exchange
    /// through the compiled pipeline (no error handler).
    async fn run_route_steps(steps: Vec<BuilderStep>) -> PipelineOutcome {
        let languages = languages_with_rhai();
        let producer_ctx = ProducerContext::new();
        let registry = Arc::new(Mutex::new(Registry::new()));
        let beans = Arc::new(Mutex::new(BeanRegistry::new()));
        let component_ctx: Arc<dyn ComponentContext> = Arc::new(DirectOnlyComponentContext);
        let rt: Arc<dyn RuntimeObservability> = Arc::new(NoopRuntimeObservability);

        let compiled = resolve_steps(
            steps,
            &producer_ctx,
            rt,
            &registry,
            &languages,
            &beans,
            None,
            component_ctx,
            Some("r1"),
            &FunctionStagingMode::DirectAdd,
            &crate::IdempotentRegistry::new(),
            &crate::ClaimCheckRegistry::new(),
            &crate::CacheRegistry::new(),
            None,
            crate::intercept::InterceptRules::default(),
        )
        .expect("route should compile");

        run_steps(
            SharedSnapshot(Arc::from(compiled)),
            Exchange::new(Message::new("payload")),
            None,
            false,
            "r1",
            &PipelineRuntimeCtx::compile_time(),
        )
        .await
    }

    /// A failing `set_property` expression must fail the step with a typed
    /// `ExpressionFailed` carrying the compiled metadata. `x` is absent: the
    /// setter writes nothing on failure and the pipeline stops before
    /// `to: direct:b`.
    #[tokio::test]
    async fn set_property_expression_error_fails_step() {
        let steps = vec![
            BuilderStep::DeclarativeSetProperty {
                key: "x".into(),
                value_source: ValueSourceDef::Expression(LanguageExpressionDef {
                    language: "rhai".into(),
                    source: "\"no-es-un-numero\".parse_float()".into(),
                }),
            },
            BuilderStep::To("direct:b".into()),
        ];

        match run_route_steps(steps).await {
            PipelineOutcome::Failed(CamelError::ExpressionFailed {
                language,
                route_id,
                step_id,
                verb,
                ..
            }) => {
                assert_eq!(language, "rhai");
                assert_eq!(route_id, "r1");
                assert_eq!(step_id, "set_property#0");
                assert_eq!(verb, "set_property");
            }
            other => panic!(
                "expected PipelineOutcome::Failed(ExpressionFailed), got success={:?}",
                other.is_success()
            ),
        }
    }

    /// A failing `filter` predicate must propagate the error — the exchange
    /// is failed, not silently dropped, and the filter body never runs.
    #[tokio::test]
    async fn filter_predicate_error_propagates() {
        let probe_called = Arc::new(AtomicBool::new(false));
        let probe = Arc::clone(&probe_called);

        let steps = vec![BuilderStep::DeclarativeFilter {
            predicate: LanguageExpressionDef {
                language: "rhai".into(),
                source: "\"no-es-un-numero\".parse_float()".into(),
            },
            steps: vec![BuilderStep::Processor(OpaqueProcessor(
                BoxProcessor::from_fn(move |ex| {
                    probe.store(true, Ordering::SeqCst);
                    Box::pin(async move { Ok(ex) })
                }),
            ))],
        }];

        match run_route_steps(steps).await {
            PipelineOutcome::Failed(CamelError::ExpressionFailed { verb, step_id, .. }) => {
                assert_eq!(verb, "filter");
                assert_eq!(step_id, "filter#0");
            }
            other => panic!(
                "expected PipelineOutcome::Failed(ExpressionFailed), got success={:?}",
                other.is_success()
            ),
        }
        assert!(
            !probe_called.load(Ordering::SeqCst),
            "filter body must not run when the predicate evaluation fails"
        );
    }
}

#[test]
fn post_invoke_cancel_sees_the_primary_of_a_carry() {
    let bare_stop = PipelineOutcome::Failed(CamelError::ConsumerStopping);
    assert!(
        super::is_cancelled_failure(&bare_stop),
        "a bare ConsumerStopping is a cancelled failure"
    );

    let wrapped_stop = PipelineOutcome::Failed(CamelError::ConsumerStopping.with_cleanup(
        TransactionError::RollbackUncertain {
            datasource: "pg".into(),
        },
        TransactionOutcome::Detached,
    ));
    assert!(
        super::is_cancelled_failure(&wrapped_stop),
        "a carry over ConsumerStopping is still a cancelled failure"
    );

    let wrapped_io = PipelineOutcome::Failed(CamelError::Io("disk".into()).with_cleanup(
        TransactionError::RollbackUncertain {
            datasource: "pg".into(),
        },
        TransactionOutcome::Detached,
    ));
    assert!(
        !super::is_cancelled_failure(&wrapped_io),
        "a carry over a non-stop error is not a cancelled failure"
    );

    let completed = PipelineOutcome::Completed(Exchange::default());
    assert!(
        !super::is_cancelled_failure(&completed),
        "a completed outcome is not a cancelled failure"
    );
}

// ── Post-invoke dispatch-cancel short-circuit (route-stop-through-carry) ──

/// Segment that cancels the dispatch token while its first invocation is in
/// flight, then fails. The pre-step cancellation check cannot fire because the
/// token is still live when the step starts; only the post-invoke branch sees
/// a cancelled dispatch.
#[derive(Clone)]
struct CarrySegment {
    entries: Arc<AtomicUsize>,
    cancel: CancellationToken,
    error: CamelError,
}

impl OutcomePipeline for CarrySegment {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }

    fn run<'a>(
        &'a mut self,
        exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        let entries = self.entries.clone();
        let cancel = self.cancel.clone();
        let error = self.error.clone();
        Box::pin(async move {
            let entry = entries.fetch_add(1, Ordering::SeqCst);
            if entry == 0 {
                cancel.cancel();
                PipelineOutcome::Failed(error)
            } else {
                PipelineOutcome::Completed(exchange)
            }
        })
    }
}

fn carry_segment_step(segment: CarrySegment) -> CompiledStep {
    CompiledStep::Segment {
        segment: OutcomeSegment::new(Box::new(segment)),
        body_contract: None,
        lifecycle: None,
        label: Some("transacted".into()),
    }
}

/// Handler double that records every entry point it is asked to run, so the
/// post-invoke short-circuit can prove the handler was never consulted.
struct CountingHandler {
    match_policy_calls: Arc<AtomicUsize>,
    retry_step_calls: Arc<AtomicUsize>,
    handle_step_calls: Arc<AtomicUsize>,
    seen_errors: Arc<Mutex<Vec<CamelError>>>,
}

#[async_trait::async_trait]
impl RouteErrorHandler for CountingHandler {
    fn match_policy(&self, error: &CamelError) -> Option<PolicyId> {
        self.match_policy_calls.fetch_add(1, Ordering::SeqCst);
        self.seen_errors
            .lock()
            .expect("seen_errors mutex not poisoned")
            .push(error.clone());
        Some(PolicyId(0))
    }

    async fn retry_step(
        &self,
        _policy: Option<PolicyId>,
        step: &mut dyn camel_api::error_handler::RetryableStep,
        original: Exchange,
        error: CamelError,
    ) -> RetryOutcome {
        self.retry_step_calls.fetch_add(1, Ordering::SeqCst);
        self.seen_errors
            .lock()
            .expect("seen_errors mutex not poisoned")
            .push(error);
        match step.invoke(original.branch_clone()).await {
            PipelineOutcome::Completed(ex) => RetryOutcome::Recovered(ex),
            PipelineOutcome::Stopped(ex) => RetryOutcome::Stopped(ex),
            PipelineOutcome::Failed(error) => RetryOutcome::Exhausted {
                exchange: original,
                error,
                policy: Some(PolicyId(0)),
            },
        }
    }

    async fn handle_step(
        &self,
        _policy: Option<PolicyId>,
        _exchange: Exchange,
        error: CamelError,
    ) -> Result<StepDisposition, CamelError> {
        self.handle_step_calls.fetch_add(1, Ordering::SeqCst);
        Ok(StepDisposition::Propagate(error))
    }

    async fn handle_boundary(
        &self,
        _kind: BoundaryKind,
        exchange: Exchange,
        _error: CamelError,
    ) -> Result<Exchange, CamelError> {
        Ok(exchange)
    }
}

async fn run_steps_under_dispatch(
    step: CompiledStep,
    handler: Arc<dyn RouteErrorHandler>,
    token: CancellationToken,
    trace: bool,
    ctx: &PipelineRuntimeCtx,
) -> PipelineOutcome {
    let steps = SharedSnapshot(Arc::from([step]));
    DISPATCH_CANCEL
        .scope(Some(token), async {
            run_steps(
                steps,
                make_test_exchange(),
                Some(handler),
                trace,
                "rt-carry",
                ctx,
            )
            .await
        })
        .await
}

/// A carry whose primary is a graceful stop short-circuits the dispatch-cancel
/// branch: the ORIGINAL outcome comes back with its cleanup context intact and
/// the handler is never consulted.
#[tokio::test]
async fn post_invoke_carry_of_consumer_stopping_short_circuits() {
    let entries = Arc::new(AtomicUsize::new(0));
    let cancel = CancellationToken::new();
    let step = carry_segment_step(CarrySegment {
        entries: Arc::clone(&entries),
        cancel: cancel.clone(),
        error: CamelError::ConsumerStopping.with_cleanup(
            TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            TransactionOutcome::Detached,
        ),
    });

    let match_policy_calls = Arc::new(AtomicUsize::new(0));
    let retry_step_calls = Arc::new(AtomicUsize::new(0));
    let handle_step_calls = Arc::new(AtomicUsize::new(0));
    let seen_errors = Arc::new(Mutex::new(Vec::new()));
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(CountingHandler {
        match_policy_calls: Arc::clone(&match_policy_calls),
        retry_step_calls: Arc::clone(&retry_step_calls),
        handle_step_calls: Arc::clone(&handle_step_calls),
        seen_errors: Arc::clone(&seen_errors),
    });

    let ctx = PipelineRuntimeCtx::compile_time();
    let result = run_steps_under_dispatch(step, handler, cancel, false, &ctx).await;

    match result {
        PipelineOutcome::Failed(CamelError::WithCleanup {
            primary,
            cleanup,
            outcome: finalization,
        }) => {
            assert!(
                matches!(*primary, CamelError::ConsumerStopping),
                "the carry's primary must stay ConsumerStopping, got: {primary:?}"
            );
            assert!(
                matches!(
                    cleanup,
                    TransactionError::RollbackUncertain { ref datasource } if datasource == "pg"
                ),
                "the carry's cleanup context must be preserved, got: {cleanup:?}"
            );
            assert!(
                matches!(finalization, TransactionOutcome::Detached),
                "the carry's finalization must stay Detached, got: {finalization:?}"
            );
        }
        other => panic!("expected the original carry, got: {other:?}"),
    }
    assert_eq!(
        entries.load(Ordering::SeqCst),
        1,
        "the segment must be invoked exactly once"
    );
    assert_eq!(
        match_policy_calls.load(Ordering::SeqCst),
        0,
        "a cancelled dispatch must not consult match_policy"
    );
    assert_eq!(
        retry_step_calls.load(Ordering::SeqCst),
        0,
        "a cancelled dispatch must not retry"
    );
    assert_eq!(
        handle_step_calls.load(Ordering::SeqCst),
        0,
        "a cancelled dispatch must not consult handle_step"
    );
    assert!(
        seen_errors
            .lock()
            .expect("seen_errors mutex not poisoned")
            .is_empty(),
        "the handler must see no errors on a cancelled dispatch"
    );
}

/// A business error that carries transaction context is NOT a cancelled
/// failure: the dispatch marker fired, but the primary is not a graceful stop,
/// so the handler still gets the retry and the pipeline recovers.
#[tokio::test]
async fn post_invoke_carry_of_a_business_error_still_retries() {
    let entries = Arc::new(AtomicUsize::new(0));
    let cancel = CancellationToken::new();
    let step = carry_segment_step(CarrySegment {
        entries: Arc::clone(&entries),
        cancel: cancel.clone(),
        error: CamelError::ProcessorError("boom".into()).with_cleanup(
            TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            TransactionOutcome::Detached,
        ),
    });

    let match_policy_calls = Arc::new(AtomicUsize::new(0));
    let retry_step_calls = Arc::new(AtomicUsize::new(0));
    let handle_step_calls = Arc::new(AtomicUsize::new(0));
    let seen_errors = Arc::new(Mutex::new(Vec::new()));
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(CountingHandler {
        match_policy_calls: Arc::clone(&match_policy_calls),
        retry_step_calls: Arc::clone(&retry_step_calls),
        handle_step_calls: Arc::clone(&handle_step_calls),
        seen_errors: Arc::clone(&seen_errors),
    });

    let ctx = PipelineRuntimeCtx::compile_time();
    let result = run_steps_under_dispatch(step, handler, cancel, false, &ctx).await;

    assert_eq!(
        match_policy_calls.load(Ordering::SeqCst),
        1,
        "a business error must still consult match_policy"
    );
    assert_eq!(
        retry_step_calls.load(Ordering::SeqCst),
        1,
        "a business error must still be retried"
    );
    assert_eq!(
        entries.load(Ordering::SeqCst),
        2,
        "the segment must be invoked once per attempt"
    );
    assert!(
        matches!(result, PipelineOutcome::Completed(_)),
        "a recovered retry must end the pipeline Completed, got: {result:?}"
    );

    let seen = seen_errors.lock().expect("seen_errors mutex not poisoned");
    assert_eq!(
        seen.len(),
        2,
        "both hook points (match_policy, retry_step) must see the error"
    );
    for (error, hook) in [(&seen[0], "match_policy"), (&seen[1], "retry_step")] {
        match error {
            CamelError::WithCleanup {
                primary,
                cleanup,
                outcome: finalization,
            } => {
                assert!(
                    matches!(**primary, CamelError::ProcessorError(ref msg) if msg == "boom"),
                    "at {hook}: the carry's primary must stay ProcessorError(\"boom\"), got: {primary:?}"
                );
                assert!(
                    matches!(
                        cleanup,
                        TransactionError::RollbackUncertain { datasource } if datasource == "pg"
                    ),
                    "at {hook}: the carry's cleanup context must be preserved, got: {cleanup:?}"
                );
                assert!(
                    matches!(finalization, TransactionOutcome::Detached),
                    "at {hook}: the carry's finalization must stay Detached, got: {finalization:?}"
                );
            }
            other => panic!("at {hook}: expected the intact carry, got: {other:?}"),
        }
    }
}

/// The traced (`trace = true`) path short-circuits a carried stop the same way
/// the untraced path does: no retry, no disposition counter.
#[tokio::test]
async fn carried_stop_does_not_emit_retry_attempts() {
    let entries = Arc::new(AtomicUsize::new(0));
    let cancel = CancellationToken::new();
    let step = carry_segment_step(CarrySegment {
        entries: Arc::clone(&entries),
        cancel: cancel.clone(),
        error: CamelError::ConsumerStopping.with_cleanup(
            TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            TransactionOutcome::Detached,
        ),
    });

    let match_policy_calls = Arc::new(AtomicUsize::new(0));
    let retry_step_calls = Arc::new(AtomicUsize::new(0));
    let handle_step_calls = Arc::new(AtomicUsize::new(0));
    let seen_errors = Arc::new(Mutex::new(Vec::new()));
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(CountingHandler {
        match_policy_calls: Arc::clone(&match_policy_calls),
        retry_step_calls: Arc::clone(&retry_step_calls),
        handle_step_calls: Arc::clone(&handle_step_calls),
        seen_errors: Arc::clone(&seen_errors),
    });

    let recorder = Arc::new(LanguageMetricRecorder::default());
    let ctx = PipelineRuntimeCtx {
        metrics: recorder.clone(),
        route_id: "rt-carry".into(),
    };
    let result = run_steps_under_dispatch(step, handler, cancel, true, &ctx).await;

    match result {
        PipelineOutcome::Failed(CamelError::WithCleanup {
            primary,
            cleanup,
            outcome: finalization,
        }) => {
            assert!(
                matches!(*primary, CamelError::ConsumerStopping),
                "the carry's primary must stay ConsumerStopping, got: {primary:?}"
            );
            assert!(
                matches!(
                    cleanup,
                    TransactionError::RollbackUncertain { ref datasource } if datasource == "pg"
                ),
                "the carry's cleanup context must be preserved, got: {cleanup:?}"
            );
            assert!(
                matches!(finalization, TransactionOutcome::Detached),
                "the carry's finalization must stay Detached, got: {finalization:?}"
            );
        }
        other => panic!("expected the original carry, got: {other:?}"),
    }
    assert_eq!(
        entries.load(Ordering::SeqCst),
        1,
        "the segment must be invoked exactly once"
    );
    assert_eq!(
        match_policy_calls.load(Ordering::SeqCst),
        0,
        "a cancelled dispatch must not consult match_policy"
    );
    assert_eq!(
        retry_step_calls.load(Ordering::SeqCst),
        0,
        "a cancelled dispatch must not retry"
    );
    assert_eq!(
        handle_step_calls.load(Ordering::SeqCst),
        0,
        "a cancelled dispatch must not consult handle_step"
    );
    assert!(
        seen_errors
            .lock()
            .expect("seen_errors mutex not poisoned")
            .is_empty(),
        "the handler must see no errors on a cancelled dispatch"
    );
    assert!(
        recorder
            .counter_calls_named("pipeline_disposition")
            .is_empty(),
        "a carried stop must emit no disposition counter, got: {:?}",
        recorder.counter_calls_named("pipeline_disposition")
    );
    // Classification guard, not a short-circuit witness: the language counter
    // filters on the primary, so this can only fire if a future classification
    // change starts treating a stop as a language failure. The disposition
    // assertion above is the one a reverted branch breaks.
    assert!(
        recorder.counter_calls().is_empty(),
        "a carried stop must emit no language-eval counter, got: {:?}",
        recorder.counter_calls()
    );
}

/// A bare `ConsumerStopping` keeps the pre-carry behaviour: the same error is
/// returned and the handler is never consulted.
#[tokio::test]
async fn post_invoke_bare_consumer_stopping_is_unchanged() {
    let entries = Arc::new(AtomicUsize::new(0));
    let cancel = CancellationToken::new();
    let step = carry_segment_step(CarrySegment {
        entries: Arc::clone(&entries),
        cancel: cancel.clone(),
        error: CamelError::ConsumerStopping,
    });

    let match_policy_calls = Arc::new(AtomicUsize::new(0));
    let retry_step_calls = Arc::new(AtomicUsize::new(0));
    let handle_step_calls = Arc::new(AtomicUsize::new(0));
    let seen_errors = Arc::new(Mutex::new(Vec::new()));
    let handler: Arc<dyn RouteErrorHandler> = Arc::new(CountingHandler {
        match_policy_calls: Arc::clone(&match_policy_calls),
        retry_step_calls: Arc::clone(&retry_step_calls),
        handle_step_calls: Arc::clone(&handle_step_calls),
        seen_errors: Arc::clone(&seen_errors),
    });

    let ctx = PipelineRuntimeCtx::compile_time();
    let result = run_steps_under_dispatch(step, handler, cancel, false, &ctx).await;

    assert!(
        matches!(
            result,
            PipelineOutcome::Failed(CamelError::ConsumerStopping)
        ),
        "a bare ConsumerStopping must pass through unchanged, got: {result:?}"
    );
    assert_eq!(
        entries.load(Ordering::SeqCst),
        1,
        "the segment must be invoked exactly once"
    );
    assert_eq!(
        match_policy_calls.load(Ordering::SeqCst),
        0,
        "a cancelled dispatch must not consult match_policy"
    );
    assert_eq!(
        retry_step_calls.load(Ordering::SeqCst),
        0,
        "a cancelled dispatch must not retry"
    );
    assert_eq!(
        handle_step_calls.load(Ordering::SeqCst),
        0,
        "a cancelled dispatch must not consult handle_step"
    );
    assert!(
        seen_errors
            .lock()
            .expect("seen_errors mutex not poisoned")
            .is_empty(),
        "the handler must see no errors on a cancelled dispatch"
    );
}
