use std::time::{Duration, Instant};

use camel_core::context::CamelContext;
use criterion::{Criterion, criterion_group, criterion_main};

fn bench_context_creation(c: &mut Criterion) {
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut group = c.benchmark_group("context/creation");
    group.bench_function("new_empty", |b| {
        b.to_async(&rt).iter_custom(|iters| async move {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                let start = Instant::now();
                let mut ctx = CamelContext::builder()
                    .build()
                    .await
                    .expect("build context");
                total += start.elapsed();
                ctx.abort().await;
            }
            total
        })
    });
    group.finish();
}

criterion_group!(benches, bench_context_creation);
criterion_main!(benches);
