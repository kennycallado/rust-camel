# Tracing capture guards: convention and inventory (rc-puo4f)

Convention for the `ensure_global_tracing_default` test guard and the
inventory of every guard copy, refreshed 2026-11-01 by mission 487 and
2026-11-06 by mission 513 (bd rc-c436d) for the shared log-capture
promotion (bd rc-421es).
Source of the copies: commit `36ca7c73` (mission 167, bd rc-img5),
which audited 29 files repo-wide and healed 21 of them with the
`c3853198`-pattern OnceLock guard. This note consolidates the copies
that have a natural shared home and records the rules for new ones;
mission 487 added `camel-template/src/test_support.rs` for the
template capture helpers.

## The poison mechanism

`tracing` caches each callsite's `Interest` process-wide from its
FIRST macro execution, evaluated against the executing thread's
dispatcher. A subscriber-less thread resolves `NoSubscriber` and the
cache stores `Interest::never` for that callsite. A later test that
captures through a thread-local `set_default`/`with_default`
subscriber then gets its events filtered before they reach the layer:
the capture asserts fail, or worse, negative asserts pass vacuously.
The failure is intermittent under parallel test load because it
depends on which sibling test hits the shared callsite first. First
diagnosed and fixed in `c3853198` (bd rc-zushg): 0 fails across 286+
worst-case runs, from 27/40 on the minimal pair.

## The guard

```rust
fn ensure_global_tracing_default() {
    static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if INIT.set(()).is_ok() {
        let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
    }
}
```

Every capture helper (`capture_warns`, `capture_sink`,
`capture_guardrail`, and similar) calls it before installing its
thread-local subscriber. The bare registry as global default heals
prior poison (a dispatch install rebuilds the interest cache) and
floors future rebuilds at `sometimes`, so captures consult their own
subscriber again.

## NO-UNWRAP rule

Never `unwrap`/`expect` the result of `set_global_default` in test
code. The call is first-wins per process: an `Err` means a sibling
guard, or an earlier test, already installed a global default — which
is the desired state. Discard the result with `let _ =`. Unwrapping
would turn benign first-wins into an intermittent panic under
parallel load (e_glm stage-4 note, mission 167).

## Shared home vs per-file copy

New capture helpers first try the promoted shared module:
`camel_component_api::test_support::log_capture` (feature
`test-support`; the `tracing-test` global-buffer family sits behind
the opt-in `traced-test-capture` feature). A consumer crate reaches
the shared module through a dev-dependency on `camel-component-api`
with those features. That dev-dependency edge is the sanctioned shape
(bd rc-421es); it supersedes the older "do not invent cross-crate
test-deps" rule for this one dependency only. The shared module
installs thread-local subscribers and never installs the process-global
default, so every test binary keeps its own OnceLock guard. The shared
module holds no guard copy and stays out of the inventory counts.

A per-file guard copy remains correct when:

- the test binary has no dev-dependency on `camel-component-api`, and
  one capture site does not justify the new edge;
- the crate keeps an in-crate natural home that also holds the local
  guard (`camel-config` `config.rs` and `camel-processor`
  `test_log_capture.rs` delegate their capture families to the shared
  module and keep their guards);
- the helper documents a deliberate do-not-merge decision
  (`camel-processor` `data_format/test_util.rs`).

In-crate natural homes still exist for binaries that do not use the
shared module:

- A crate-level `#[cfg(test)]` test module (`camel-dsl`:
  `src/lib.rs` `test_support`).
- A crate-local capture helper module (`camel-config`:
  `src/config.rs` `log_capture`, now a delegation wrapper).
- A `tests/common` module for integration binaries
  (`camel-config`: `tests/common/mod.rs`).

Where no natural home exists, keep the per-file copy. Do not invent
new crates or `pub` API to deduplicate (mission 167 convention
decision). Multiple copies inside one test
binary are harmless: each copy has its own `OnceLock`, exactly one
`set_global_default` succeeds, and the losers ignore the expected
`Err`. The guard is per-binary state; per-binary duplication is
inherent and accepted.

## Inventory (33 guard bodies / 31 files)

### Natural homes (7)

| Location | Serves |
| --- | --- |
| `camel-dsl/src/lib.rs` (`test_support`) | `discovery.rs`, `env_int_probe.rs` call sites |
| `camel-config/src/config.rs` (`log_capture`) | `config_tests/parity_golden_tests.rs` call site; `capture_warns` now delegates to `camel_component_api::test_support::log_capture`, the guard body stays (rc-421es) |
| `camel-config/tests/common/mod.rs` | `tests/cache_repo_config.rs` call site (consolidated here by rc-puo4f) |
| `camel-component-wasm/tests/common/mod.rs` | `tests/source_bind_gate.rs` call site (guard consolidated here by rc-puo4f; the `source_bind_gate` capture family moved to the shared module by rc-421es) |
| `camel-core/tests/route_interception/common.rs` | `tests/route_interception/support.rs` `capture_tracing` call site (floor added by rc-6jarb) |
| `camel-template/src/test_support.rs` (`#[cfg(all(test, feature = "default"))]`) | `producer.rs` tests; added by mission 487 |
| `camel-processor/src/test_log_capture.rs` (`ensure_global_registry`) | `error_handler.rs` and `do_try_segment.rs` call sites; replaced the removed `error_handler.rs` copy; now a delegation shim over the shared module, guard stays local (rc-421es) |

### Per-file copies, no natural home in the binary (16)

`camel-core` lib binary (no crate-level test module):

- `src/cache/disk_offload_tests.rs` (shared with
  `disk_offload_reclaim_tests.rs` within the disk-offload tree only)
- `src/cache/redb.rs`
- `src/hot_reload/adapters/reload_watcher.rs` (inline in `mod tests`;
  added by mission 720 / rc-psohd for the discovery-abort WARN capture)
- `src/lifecycle/adapters/route_controller_trait_tests.rs` (capture
  families come from the shared module; the guard body stays, rc-421es)
- `src/lifecycle/adapters/route_compiler_span_tests.rs`
- `src/lifecycle/adapters/consumer_management.rs`
- `src/lifecycle/application/context_lifecycle.rs`
- `src/step/function_step.rs` (inline in the span test)

`camel-processor` lib binary (no crate-level test module;
`data_format/test_util.rs` is data-format-scoped and keeps its own —
its header records a deliberate do-not-merge decision for capture
recorders):

- `src/wire_tap.rs`
- `src/cache_eip.rs` (inline in `EventRecorder::install`)
- `src/data_format/test_util.rs` (inline in `warn_capture`)
- `src/intercept_compose.rs`
- `src/multicast_segment_tests.rs`

`camel-jms` lib binary (no crate-level test module):

- `src/component.rs`
- `src/consumer.rs`

`camel-mail` lib binary (crate-level test module in `component.rs`
serves its own call sites):

- `camel-component-mail/src/component.rs` (guard and `capture_sink` added
  by mission 494, 2026-11-05)

### Per-file copies, sole copy in their binary (10 bodies / 8 files)

- `camel-bundles/src/lib.rs` (inline in `logquiet_regression_tests`)
- `camel-cli/src/commands/run_tests.rs` (sole guard in the camel-cli lib
  test binary; added by mission 720 / rc-psohd for the `watch_flatten_*`
  flatten captures)
- `camel-cxf/src/pool_env_test.rs` (inline in `capture_sink`;
  floor added by rc-6jarb)
- `camel-cxf/tests/consumer_profile_test.rs`
- `camel-ws/src/lib.rs` (**3 bodies**, three inline copies in its
  `mod tests`)
- `camel-otel/src/service_tests.rs` (current path, under `crates/services/`)
- `camel-integration-test/src/doc_parse_test.rs`
- `camel-component-api/src/network_retry_tests.rs` (pattern origin,
  `c3853198`)

### Traced global-buffer users (not in the counts)

`#[traced_test]` tests do not use the OnceLock guard. The
camel-platform-kubernetes trio in `src/platform_service.rs`
(`note_renewal_epoch_regression_logs_warning`,
`note_renewal_epoch_equal_and_none_emit_no_epoch_log`,
`recreate_after_delete_does_not_regress_term`) imports
`lock_log_capture`, `clear_captured_logs`, and
`captured_records_containing` from
`camel_component_api::test_support::log_capture::traced` (features
`test-support` and `traced-test-capture`). rc-421es deleted the local
copies of those three functions.

Count note (2026-11-01; `camel-mail` added 2026-11-05 by mission 494;
re-verified 2026-11-06 by mission 513, rc-c436d; `camel-core`
`reload_watcher.rs` and `camel-cli` `run_tests.rs` added 2026-12-13 by
mission 720, rc-psohd):
the groups sum 7 + 16 + 10 = 33 guard bodies across 7 + 16 + 8 = 31 files
(`camel-ws/src/lib.rs` contributes 3 bodies in 1 file). Verified with:

```sh
grep -rn "set_global_default(tracing_subscriber::registry())" --include=*.rs crates/ | wc -l
# 31
grep -rn "set_global_default(tracing_subscriber::registry())" --include=*.rs crates/ \
  | sed 's/:[0-9]*:.*//' | sort -u | wc -l
# 29
```

`network_retry_tests.rs` predates `36ca7c73` (`c3853198`, pattern
origin); rc-puo4f relocated the `cache_repo_config` and
`source_bind_gate` bodies into their crates' `tests/common`; rc-6jarb
added the floors for the previously-uncovered `route_interception_test`
and camel-cxf lib binaries. Any new capture test reuses its binary's
existing guard or follows this table's classification.

Not this pattern: `camel-component-mcp/tests/common/mod.rs` installs a
global *recording* subscriber via `set_global_default` (OnceLock plus
`expect`) because the rmcp transport polls on its own task and a
thread-local capture would miss those events. `camel-rabbitmq/tests/common/mod.rs`
does the same with `expect` at line 517, because the engine logs from
spawned tasks. That is a deliberate, self-documented different pattern,
not a guard copy: each `expect` is justified in its own module docs —
no other global default exists in those binaries, so an install failure
is a hard test-infra error, not a first-wins race. Both recording
subscribers are excluded from the 31.
