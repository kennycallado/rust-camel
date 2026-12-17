use std::hint::black_box;

use camel_api::{
    Exchange, FilterPredicate, Message, OutcomePipeline, OutcomeSegment, PipelineOutcome,
    PredicateSource, Value,
};
use camel_processor::FilterSegment;
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};

#[derive(Clone)]
struct Passthrough;

impl OutcomePipeline for Passthrough {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }
    fn run<'a>(
        &'a mut self,
        exchange: Exchange,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = PipelineOutcome> + Send + 'a>> {
        Box::pin(async move { PipelineOutcome::Completed(exchange) })
    }
}

fn filter_segment() -> FilterSegment {
    FilterSegment {
        predicate: PredicateSource::Sync(FilterPredicate::new(|ex: &Exchange| {
            ex.input
                .body
                .as_text()
                .map(|text| text.contains("target"))
                .unwrap_or(false)
        })),
        body: OutcomeSegment::new(Box::new(Passthrough)),
    }
}

fn filter_segment_header() -> FilterSegment {
    FilterSegment {
        predicate: PredicateSource::Sync(FilterPredicate::new(|ex: &Exchange| {
            ex.input.header("pass").is_some()
        })),
        body: OutcomeSegment::new(Box::new(Passthrough)),
    }
}

fn bench_filter_hit_rates(c: &mut Criterion) {
    let mut group = c.benchmark_group("filter/hit_rate");
    let rt = tokio::runtime::Runtime::new().unwrap();

    for hit_rate in [0, 50, 100] {
        let segment = filter_segment();
        let mut idx = 0usize;

        group.bench_with_input(BenchmarkId::new("hit_rate", hit_rate), &hit_rate, |b, _| {
            b.to_async(&rt).iter_batched(
                || {
                    let current = idx;
                    idx = idx.wrapping_add(1);
                    let body = match hit_rate {
                        0 => format!("miss-{current}"),
                        50 => {
                            if current.is_multiple_of(2) {
                                format!("target-match-{current}")
                            } else {
                                format!("miss-{current}")
                            }
                        }
                        100 => format!("target-match-{current}"),
                        _ => unreachable!(),
                    };
                    (segment.clone(), Exchange::new(Message::new(body)))
                },
                |(mut segment, ex)| async move {
                    let out = black_box(segment.run(black_box(ex)).await);
                    (segment, out)
                },
                BatchSize::SmallInput,
            )
        });
    }
    group.finish();
}

fn bench_filter_throughput(c: &mut Criterion) {
    let mut group = c.benchmark_group("filter/throughput");
    group.throughput(Throughput::Elements(100));
    let rt = tokio::runtime::Runtime::new().unwrap();

    let segment = filter_segment_header();

    group.bench_function("100_messages", |b| {
        b.to_async(&rt).iter_batched(
            || {
                let exchanges: Vec<Exchange> = (0..100)
                    .map(|i| {
                        let mut ex = Exchange::new(Message::new(format!("msg-{i}")));
                        ex.input.set_header("pass", Value::String("yes".into()));
                        ex
                    })
                    .collect();
                (segment.clone(), exchanges)
            },
            |(mut segment, exchanges)| async move {
                for ex in exchanges {
                    black_box(segment.run(ex).await);
                }
                segment
            },
            BatchSize::SmallInput,
        )
    });
    group.finish();
}

criterion_group!(benches, bench_filter_hit_rates, bench_filter_throughput);
criterion_main!(benches);
