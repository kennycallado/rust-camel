//! Parallel EIPs without a Tokio runtime.
//!
//! These tests drive `SplitSegment` and `MulticastSegment` with
//! `futures::executor::block_on`, so no Tokio runtime is ambient and the
//! branches run cooperatively on the calling task. They pin the observable
//! contract that must survive that mode: ordering, bounded concurrency, real
//! overlap, error propagation, lowest-index Stop, and cancel-on-drop.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll};

use camel_api::{
    AggregationStrategy, Body, CamelError, Exchange, Message, OutcomePipeline, OutcomeSegment,
    PipelineOutcome, SplitSource, split_body_lines,
};
use camel_processor::{MulticastSegment, SplitSegment};
use futures::executor::block_on as cooperative_block_on;

/// Both execution modes must satisfy the same contract: `Cooperative` has no
/// ambient Tokio runtime, `Tasks` runs inside one (the native path).
#[derive(Clone, Copy, Debug)]
enum Mode {
    Cooperative,
    Tasks,
}

const MODES: [Mode; 2] = [Mode::Cooperative, Mode::Tasks];

fn block_on<F: Future>(mode: Mode, fut: F) -> F::Output {
    match mode {
        Mode::Cooperative => cooperative_block_on(fut),
        Mode::Tasks => tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime")
            .block_on(fut),
    }
}

/// Yields to the scheduler `n` times, forcing branches to interleave.
struct YieldFor(u32);

impl Future for YieldFor {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 == 0 {
            Poll::Ready(())
        } else {
            self.0 -= 1;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

#[derive(Clone, Default)]
struct Gauge {
    in_flight: Arc<AtomicUsize>,
    max_in_flight: Arc<AtomicUsize>,
    started: Arc<AtomicUsize>,
}

/// Branch body: yields `yields(body)` times, then maps the body to an outcome.
#[derive(Clone)]
struct Probe {
    gauge: Gauge,
    yields: fn(&str) -> u32,
    fail_on: Option<&'static str>,
    stop_on: &'static [&'static str],
}

impl Probe {
    fn new(yields: fn(&str) -> u32) -> Self {
        Self {
            gauge: Gauge::default(),
            yields,
            fail_on: None,
            stop_on: &[],
        }
    }
}

impl OutcomePipeline for Probe {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }

    fn run<'a>(
        &'a mut self,
        mut exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        Box::pin(async move {
            let text = exchange
                .input
                .body
                .as_text()
                .unwrap_or_default()
                .to_string();
            let g = &self.gauge;
            g.started.fetch_add(1, Ordering::SeqCst);
            let now = g.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            g.max_in_flight.fetch_max(now, Ordering::SeqCst);
            YieldFor((self.yields)(&text)).await;
            g.in_flight.fetch_sub(1, Ordering::SeqCst);
            if self.fail_on == Some(text.as_str()) {
                return PipelineOutcome::Failed(CamelError::ProcessorError(format!("fail {text}")));
            }
            if self.stop_on.contains(&text.as_str()) {
                exchange.input.body = Body::Text(format!("stopped-{text}"));
                return PipelineOutcome::Stopped(exchange);
            }
            exchange.input.body = Body::Text(format!("done-{text}"));
            PipelineOutcome::Completed(exchange)
        })
    }
}

fn split(probe: Probe, parallel_limit: Option<usize>, stop_on_exception: bool) -> SplitSegment {
    SplitSegment {
        splitter: SplitSource::Sync(split_body_lines()),
        body: OutcomeSegment::new(Box::new(probe)),
        parallel: true,
        parallel_limit,
        stop_on_exception,
        max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
        aggregation: AggregationStrategy::CollectAll,
    }
}

fn lines(n: usize) -> Exchange {
    let body = (0..n)
        .map(|i| format!("i{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    Exchange::new(Message::new(body))
}

fn collected(outcome: PipelineOutcome) -> Vec<String> {
    match outcome {
        PipelineOutcome::Completed(ex) => match ex.input.body {
            Body::Json(serde_json::Value::Array(items)) => items
                .into_iter()
                .map(|v| v.as_str().unwrap_or_default().to_string())
                .collect(),
            other => panic!("unexpected aggregate body {other:?}"),
        },
        other => panic!("expected Completed, got {other:?}"),
    }
}

/// Later fragments finish first, yet the aggregate keeps fragment order.
#[test]
fn split_parallel_keeps_fragment_order_without_a_runtime() {
    for mode in MODES {
        let probe = Probe::new(|t| match t {
            "i0" => 9,
            "i1" => 6,
            "i2" => 3,
            _ => 0,
        });
        let mut seg = split(probe, None, true);
        let out = collected(block_on(mode, seg.run(lines(4))));
        assert_eq!(out, ["done-i0", "done-i1", "done-i2", "done-i3"]);
    }
}

/// Unlimited parallelism really overlaps the branches (not sequential).
#[test]
fn split_parallel_overlaps_branches() {
    for mode in MODES {
        let probe = Probe::new(|_| 5);
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, None, true);
        let _ = block_on(mode, seg.run(lines(6)));
        assert_eq!(gauge.max_in_flight.load(Ordering::SeqCst), 6);
    }
}

/// `parallel_limit` bounds concurrency and still saturates it.
#[test]
fn split_parallel_limit_bounds_concurrency() {
    for mode in MODES {
        let probe = Probe::new(|_| 5);
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, Some(2), true);
        let out = collected(block_on(mode, seg.run(lines(7))));
        assert_eq!(out.len(), 7);
        assert_eq!(gauge.max_in_flight.load(Ordering::SeqCst), 2);
        assert_eq!(gauge.in_flight.load(Ordering::SeqCst), 0);
    }
}

/// `stop_on_exception=true` reports the failure but never aborts in-flight
/// fragments (spec: no abrupt abort), so every fragment still ran.
#[test]
fn split_parallel_failure_propagates_after_all_fragments_ran() {
    for mode in MODES {
        let mut probe = Probe::new(|_| 2);
        probe.fail_on = Some("i2");
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, None, true);
        match block_on(mode, seg.run(lines(5))) {
            PipelineOutcome::Failed(CamelError::ProcessorError(m)) => assert_eq!(m, "fail i2"),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(gauge.started.load(Ordering::SeqCst), 5);
    }
}

/// `stop_on_exception=false` lets every fragment run, then reports the last
/// failure (split contract: the failure is not laundered into success).
#[test]
fn split_parallel_collects_failures_and_reports_last() {
    for mode in MODES {
        let mut probe = Probe::new(|_| 1);
        probe.fail_on = Some("i1");
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, None, false);
        match block_on(mode, seg.run(lines(3))) {
            PipelineOutcome::Failed(CamelError::ProcessorError(m)) => assert_eq!(m, "fail i1"),
            other => panic!("{mode:?}: expected Failed, got {other:?}"),
        }
        assert_eq!(gauge.started.load(Ordering::SeqCst), 3, "{mode:?}");
    }
}

/// With several Stop branches, the lowest fragment index wins.
#[test]
fn split_parallel_lowest_index_stop_wins() {
    for mode in MODES {
        let mut probe = Probe::new(|t| if t == "i1" { 8 } else { 1 });
        probe.stop_on = &["i1", "i3"];
        let mut seg = split(probe, None, true);
        match block_on(mode, seg.run(lines(5))) {
            PipelineOutcome::Stopped(ex) => assert_eq!(ex.input.body.as_text(), Some("stopped-i1")),
            other => panic!("expected Stopped, got {other:?}"),
        }
    }
}

fn multicast(
    probes: Vec<Probe>,
    limit: Option<usize>,
    stop_on_exception: bool,
) -> MulticastSegment {
    MulticastSegment {
        branches: probes
            .into_iter()
            .map(|p| OutcomeSegment::new(Box::new(p)))
            .collect(),
        parallel: true,
        parallel_limit: limit,
        stop_on_exception,
        timeout: None,
        aggregator: Arc::new(|exchanges: Vec<Exchange>| {
            let mut out = exchanges.first().cloned().unwrap_or_default();
            let joined = exchanges
                .iter()
                .map(|e| e.input.body.as_text().unwrap_or_default().to_string())
                .collect::<Vec<_>>()
                .join(",");
            out.input.body = Body::Text(joined);
            out
        }),
    }
}

/// Multicast branches overlap; aggregation follows branch index order.
#[test]
fn multicast_parallel_overlaps_and_orders_results() {
    for mode in MODES {
        let slow = Probe::new(|_| 9);
        let fast = Probe::new(|_| 0);
        let gauge_slow = slow.gauge.clone();
        let mut seg = multicast(vec![slow, fast.clone(), fast], None, true);
        match block_on(mode, seg.run(Exchange::new(Message::new("m")))) {
            PipelineOutcome::Completed(ex) => {
                assert_eq!(ex.input.body.as_text(), Some("done-m,done-m,done-m"));
            }
            other => panic!("expected Completed, got {other:?}"),
        }
        assert_eq!(gauge_slow.in_flight.load(Ordering::SeqCst), 0);
    }
}

/// Multicast `parallel_limit` bounds concurrent branches (backpressure).
#[test]
fn multicast_parallel_limit_bounds_concurrency() {
    for mode in MODES {
        let shared = Gauge::default();
        let probes = (0..5)
            .map(|_| {
                let mut p = Probe::new(|_| 4);
                p.gauge = shared.clone();
                p
            })
            .collect();
        let mut seg = multicast(probes, Some(2), true);
        let _ = block_on(mode, seg.run(Exchange::new(Message::new("m"))));
        assert_eq!(shared.max_in_flight.load(Ordering::SeqCst), 2);
    }
}

/// `stop_on_exception=true` returns the lowest-index failure.
#[test]
fn multicast_parallel_failure_propagates() {
    for mode in MODES {
        let mut failing = Probe::new(|_| 1);
        failing.fail_on = Some("m");
        let ok = Probe::new(|_| 3);
        let mut seg = multicast(vec![ok, failing], None, true);
        match block_on(mode, seg.run(Exchange::new(Message::new("m")))) {
            PipelineOutcome::Failed(CamelError::ProcessorError(m)) => assert_eq!(m, "fail m"),
            other => panic!("expected Failed, got {other:?}"),
        }
    }
}

struct DropFlag(Arc<AtomicBool>);
impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[derive(Clone)]
struct Never(Arc<AtomicBool>);

impl OutcomePipeline for Never {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }
    fn run<'a>(
        &'a mut self,
        _exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        let flag = DropFlag(Arc::clone(&self.0));
        Box::pin(async move {
            let _flag = flag;
            std::future::pending::<()>().await;
            unreachable!()
        })
    }
}

/// Dropping the run future cancels every in-flight branch (cancel-on-drop).
#[test]
fn dropping_the_run_future_cancels_branches() {
    let dropped = Arc::new(AtomicBool::new(false));
    let mut seg = multicast(vec![], None, true);
    seg.branches = vec![
        OutcomeSegment::new(Box::new(Never(Arc::clone(&dropped)))),
        OutcomeSegment::new(Box::new(Never(Arc::clone(&dropped)))),
    ];
    {
        let mut fut = Box::pin(seg.run(Exchange::new(Message::new("m"))));
        let waker = futures::task::noop_waker();
        let mut cx = Context::from_waker(&waker);
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        assert!(!dropped.load(Ordering::SeqCst), "branches still running");
    }
    assert!(dropped.load(Ordering::SeqCst), "drop must cancel branches");
}
