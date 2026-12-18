//! Pipeline throughput benchmark: unwrapped vs branch-mode wrapped (`Tasks`) pipelines.
//!
//! Both series measure the same `pass_through()` workload via `compose_pipeline`,
//! with the wrapped series additionally wrapped by
//! `camel_core::route::scoped_pipeline(pipeline, BranchConcurrency::Tasks)`.
//! Measured on 2026-12-17/18 on the same host, same target dir, same cargo bench
//! invocation (`cargo bench -p camel-core --bench pipeline_throughput`) with the
//! unwrapped series as the in-run baseline.
//!
//! | Series          | steps/1 median (thrpt)     | steps/5 median (thrpt)       | steps/20 median (thrpt)        |
//! |-----------------|----------------------------|------------------------------|--------------------------------|
//! | unwrapped steps | 414.21 ns (2.4143 Melem/s)| 1.0905 µs (917.00 Kelem/s)   | 3.6105 µs (276.97 Kelem/s)     |
//! | wrapped_steps   | 471.72 ns (2.1199 Melem/s)| 1.1674 µs (856.61 Kelem/s)   | 3.8689 µs (258.47 Kelem/s)     |
//! | delta           | +57.51 ns (+13.88%)        | +76.9 ns (+7.05%)            | +258.4 ns (+7.16%)             |
//!
//! Historical pre-change medians on this host (2026-12-17, criterion `main-baseline`,
//! deleted binary — context only): steps/1 391 ns, steps/5 1.06 µs, steps/20 3.609 µs.
//!
//! Conclusion: the default-mode (`Tasks`) wrapper overhead is measured and accepted
//! for isolation (owner precedence). These numbers are evidence, not a gate. Single-run numbers: a same-host re-run showed the deltas themselves vary by up to the reported magnitude (steps/20 overlapped intervals), so read the percentages as magnitude, not constants: no
//! threshold, pass/fail criterion, or baseline comparison is asserted.

use camel_api::{
    BoxProcessor, BoxProcessorExt, BranchConcurrency, Exchange, Message, SpanKindHint,
};
use camel_core::route::{CompiledStep, PipelineRuntimeCtx, compose_pipeline, scoped_pipeline};
use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use tower::Service;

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

fn bench_pipeline_throughput(c: &mut Criterion) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut group = c.benchmark_group("pipeline/throughput");
    group.throughput(Throughput::Elements(1));

    for step_count in [1, 5, 20] {
        let steps: Vec<CompiledStep> = (0..step_count).map(|_| pass_through()).collect();
        let mut pipeline = compose_pipeline(steps.clone(), PipelineRuntimeCtx::compile_time());

        group.bench_with_input(
            BenchmarkId::new("steps", step_count),
            &step_count,
            |b, _| {
                b.to_async(&rt).iter(|| {
                    let ex = Exchange::new(Message::new("hello"));
                    pipeline.call(ex)
                });
            },
        );
    }

    for step_count in [1, 5, 20] {
        let steps: Vec<CompiledStep> = (0..step_count).map(|_| pass_through()).collect();
        let mut pipeline = scoped_pipeline(
            compose_pipeline(steps, PipelineRuntimeCtx::compile_time()),
            BranchConcurrency::Tasks,
        );

        group.bench_with_input(
            BenchmarkId::new("wrapped_steps", step_count),
            &step_count,
            |b, _| {
                b.to_async(&rt).iter(|| {
                    let ex = Exchange::new(Message::new("hello"));
                    pipeline.call(ex)
                });
            },
        );
    }

    group.finish();
}

criterion_group!(benches, bench_pipeline_throughput);
criterion_main!(benches);
