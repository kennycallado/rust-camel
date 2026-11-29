# Probe log — mission 650

## P1: today's DSL rejects the `metric` step (reproduction)

Command (worktree, `CARGO_TARGET_DIR=/home/shared/tmp/dsl-metric-step/target`):

```text
cargo test -p camel-dsl --test metric_step_repro_test -- --nocapture
```

Observation: the parse fails before any lowering, because the untagged
`RouteDslStep` enum has no `metric` variant:

```text
REPRO-DSL-REJECTS-METRIC: Route error: YAML DSL error: YAML parse error:
routes[0].steps: data did not match any variant of untagged enum RouteDslStep
at line 6 column 7
```

Conclusion: the step is absent today; the new variant is a pure addition and
the failure mode for an unknown step stays "no matching variant".

### P1 RED: Task 0.1 scaffold test (2026-11-29)

The Task 0.1 e2e scaffold (`crates/camel-dsl/tests/metric_step_tests.rs`)
compiles and fails only at load:

```text
cargo test -p camel-dsl --test metric_step_tests -- --nocapture
```

```text
running 1 test

thread 'metric_step_inc_declares_a_counter' (3295199) panicked at crates/camel-dsl/tests/metric_step_tests.rs:91:51:
route loads and compiles: RouteError("YAML DSL error: YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep at line 6 column 7")
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
test metric_step_inc_declares_a_counter ... FAILED

failures:

failures:
    metric_step_inc_declares_a_counter

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

## P2: collector availability at lowering (code read)

`camel-dsl` compiles routes before a `CamelContext` exists; the live
`MetricsCollector` is reachable only from the Runtime's
`CompilationContext::rt.metrics()` (camel-core
`step_compilers/mod.rs:163`). A DSL-built opaque processor therefore cannot
receive the late-bound collector. The design uses one
`BuilderStep::Metric` variant plus one compiler arm as the injection seam.
