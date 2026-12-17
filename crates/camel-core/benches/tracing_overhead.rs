//! Measures local `tracing` span instrumentation plus `tracing_subscriber::fmt`
//! formatting/sink overhead (`FmtSpan::CLOSE` at `TRACE` level; distinct from
//! OpenTelemetry OTLP export overhead in `tracer.rs`, and not directly comparable
//! with pre-fix subscriber-less runs).

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use camel_api::SpanKindHint;
use camel_api::{BoxProcessor, BoxProcessorExt, Exchange, Message};
use camel_core::DetailLevel;
use camel_core::route::{
    CompiledStep, PipelineRuntimeCtx, compose_pipeline, compose_traced_pipeline,
};
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use tower::Service;
use tracing_subscriber::fmt::format::FmtSpan;

struct CountingWriter(Arc<AtomicUsize>);

impl io::Write for CountingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.fetch_add(buf.len(), Ordering::Relaxed);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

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

fn bench_tracing_overhead(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let counter = Arc::new(AtomicUsize::new(0));
    let writer_counter = Arc::clone(&counter);
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_span_events(FmtSpan::CLOSE)
        .with_writer(move || CountingWriter(Arc::clone(&writer_counter)))
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let mut group = c.benchmark_group("pipeline/tracing_overhead");
    group.throughput(Throughput::Elements(1));

    let steps: Vec<CompiledStep> = (0..10).map(|_| pass_through()).collect();
    let mut plain = compose_pipeline(steps.clone(), PipelineRuntimeCtx::compile_time());
    let mut traced = compose_traced_pipeline(
        steps,
        "bench-route",
        true,
        DetailLevel::Full,
        None,
        None,
        PipelineRuntimeCtx::compile_time(),
    );

    rt.block_on(traced.call(Exchange::new(Message::new("hello"))))
        .unwrap();
    assert!(
        counter.load(Ordering::Relaxed) > 0,
        "tracing subscriber must record span events for traced pipeline"
    );

    group.bench_function("plain_10_steps", |b| {
        b.to_async(&rt).iter(|| {
            let ex = Exchange::new(Message::new("hello"));
            plain.call(ex)
        });
    });

    group.bench_function("traced_10_steps", |b| {
        b.to_async(&rt).iter(|| {
            let ex = Exchange::new(Message::new("hello"));
            traced.call(ex)
        });
    });

    group.finish();
}

criterion_group!(benches, bench_tracing_overhead);
criterion_main!(benches);
