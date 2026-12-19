# test-determinism Specification

## Purpose
Determinism of the test suites. Tests use paused time, event-driven settling,
bounded per-test execution, deadline-bounded await loops, real loopback
servers, and guarded environment mutation, and confirmed flakes get a
quarantine registry.
## Requirements
### Requirement: Wall-clock-independent controlbus stop test

The `controlbus_stops_route` integration test in camel-test SHALL drive its timer
routes with tokio paused time (`CamelTestContextBuilder::with_time_control()` +
`TimeController::advance`) instead of relying on real wall-clock deadlines, so its
pass/fail outcome is independent of CPU contention on the host.

#### Scenario: Stop action completes under virtual time

- **GIVEN** an auto-start timer route and a one-shot trigger route whose pipeline
  calls the ControlBus stop action on the auto route
- **WHEN** the test pumps virtual time in bounded increments (advance + yield
  bursts) and the trigger tick fires
- **THEN** `mock:stop-done` receives its exchange and the auto route's status
  reaches Stopped, with no real-time sleep or wall-clock deadline on the pass path

#### Scenario: Bounded failure instead of hang

- **GIVEN** the stop trigger pipeline never delivers its exchange (regressed
  pipeline)
- **WHEN** the bounded virtual-time pump exhausts its iteration budget
- **THEN** the test fails immediately with an explicit assertion message naming
  the virtual-time budget, rather than hanging on an unbounded endpoint poll; and
  teardown runs on real time because the test resumes the clock before stopping
  the harness

#### Scenario: Flake class eliminated under CPU saturation

- **GIVEN** the host CPU is deliberately saturated while the test runs
- **WHEN** the test executes repeatedly (20 consecutive runs)
- **THEN** all runs pass, because the test clock no longer advances in real time

### Requirement: Event-driven settling for seda integration tests

The seda integration tests in camel-test that assert an exact exchange count on
a bounded-repeat timer pipeline SHALL settle by awaiting exchange arrival
(`await_exchanges`) before stopping the harness, not by sleeping a fixed
wall-clock window, so their pass/fail outcome does not depend on CPU contention
from sibling tests.

#### Scenario: Exact count settles before teardown

- **GIVEN** a timer producer with `repeatCount=K` feeding a seda endpoint whose
  consumer writes to a mock endpoint
- **WHEN** the test awaits K exchanges (Notify-based, generous deadline) and
  then stops the harness
- **THEN** the exact exchange-count assertion passes with exactly K exchanges,
  regardless of how long delivery took within the deadline

#### Scenario: Deadline is a backstop, not a gate

- **GIVEN** sibling tests in the binary run in parallel and delay delivery
  beyond the old fixed sleep window
- **WHEN** delivery still completes within the generous deadline
- **THEN** the test passes — the flake mechanism (window shorter than actual
  delivery under load) is removed

#### Scenario: Full binary stable under repetition

- **GIVEN** the complete seda_test binary (all six tests) which previously
  failed ~4/8 full-binary runs on main
- **WHEN** the binary runs 10 consecutive times
- **THEN** all 10 runs are green

### Requirement: Bounded per-test execution in the Rust library-test job

The Unit Tests (ubuntu-latest) CI job SHALL execute the container-free
Rust library-test scope (`--workspace --lib`) under cargo-nextest 0.9.143
(pinned in CI) with a checked-in `ci`
profile that terminates any single test at an effective ceiling of
approximately 90 seconds (slow-timeout period 30s x terminate-after 3),
retries each failing test exactly once for diagnostics, and treats a
retry-passing test as a FAILED run (`flaky-result = "fail"`).

#### Scenario: Hung test terminates at the ceiling

- **GIVEN** a unit test that never completes (unbounded wait)
- **WHEN** the pilot job runs under the ci profile
- **THEN** each timed-out attempt is terminated at approximately 90
  seconds with an explicit slow-timeout report, remaining selected tests
  continue because `fail-fast = false`, and the final job conclusion is
  failure

#### Scenario: Retry-pass fails the gating job

- **GIVEN** a test that fails on first attempt and passes on retry
- **WHEN** the pilot job runs with retries = 1 and flaky-result = "fail"
- **THEN** the run is reported FLAKY and the job conclusion is failure,
  so a flaky test cannot merge silently

#### Scenario: Container suites stay on cargo test

- **GIVEN** camel-test integration binaries that share containers through
  process-local fixtures
- **WHEN** the pilot lands
- **THEN** the testcontainers, K3s, and bridge suites in the Full Tests
  job keep their existing `cargo test` invocations unchanged

#### Scenario: Selection parity with the cargo baseline

- **GIVEN** the pilot's first run on main
- **WHEN** the nextest-reported selected test count is compared with the
  cargo `--workspace --lib` baseline
- **THEN** the counts match exactly, and any divergence blocks the
  rollout decision recorded in bd rc-mhsn

### Requirement: Nested-cargo tests are color-env insensitive

Every camel-cli test that spawns a nested `cargo` process and parses
its output SHALL be immune to `CARGO_TERM_COLOR=always` in the
environment (CI exports it workflow-wide). Immunity SHALL be achieved
by pinning `CARGO_TERM_COLOR=never` on the spawned cargo child and/or
stripping ANSI escapes at parse sites (the feature_profiles pattern,
bd rc-k6dln), or, where a test parses no cargo-transit output, by a
documented immunity verdict in the audit. The audit SHALL cover:
compile_command_test, compiled_artifact_test, job_one_shot_test,
job_signal_test, lint_test_doc_skip, new_test,
run_empty_discovery_test, run_exec_guard_test, run_signal_test.

#### Scenario: Color-always environment does not break output parsing

- **GIVEN** a camel-cli test from the audit set that parses child
  process output, run with `CARGO_TERM_COLOR=always` exported
- **WHEN** the test executes its assertions against captured stdout
- **THEN** the assertions pass without ANSI contamination (pin applied
  and/or escapes stripped), verified by running the full camel-cli
  suite with `CARGO_TERM_COLOR=always` exported

#### Scenario: Immunity verdicts are recorded

- **GIVEN** a test in the audit set whose parsed output never
  transits a cargo process
- **WHEN** the audit records its verdict
- **THEN** the bd rc-0omir closure note states the test as immune with
  the concrete reason (no cargo child in the parsed path, or camel's
  own piped output carries no ANSI under test capture)

### Requirement: Deadline-bounded await loops in test bodies

Every `loop` in a test function body that carries an `.await` SHALL be
bounded by a deadline: either an enclosing `tokio::time::timeout` over the
whole wait, or an attempt-bounded retry wrapped in an overall timeout —
both failing loudly when the awaited progress never arrives. A
per-iteration timeout whose expiry silently exits the loop SHALL be used
only for true quiescence drains, where expiry is the normal end of the
wait; a loop that waits for a completion marker or other externally
driven progress SHALL NOT use the silent per-iteration form — its expiry
means the progress never arrived, which is a failure. A loop that cannot
carry a deadline without killing the behavior under test (a spawned
long-lived service loop per ADR-0069 §13.2 R1) SHALL be marked
`// allow-test-wait: <reason>` with a non-empty justification. The
`lint-unbounded-wait` ratchet ceiling SHALL decrease when loop sites are
converted and SHALL never increase in this change.

#### Scenario: readiness loop fails loudly instead of hanging

- **GIVEN** a readiness-polling loop that awaits externally driven
  progress (e.g. Redis failover recovery) and the progress never arrives
- **WHEN** the test runs
- **THEN** it fails within the enclosing timeout budget with a message
  naming what was awaited, rather than parking forever on the inner await

#### Scenario: converted sites leave the unadjudicated count

- **GIVEN** the seed inventory at 9ad4290f with 37 loop-class sites and
  a ratchet ceiling of 548
- **WHEN** all conversions and justified markers are applied and
  `xtask lint-unbounded-wait` runs
- **THEN** each of the 37 sites is no longer counted (converted or
  suppressed with its recorded reason) and the ratchet ceiling is
  lowered to 511

#### Scenario: escape marker requires justification

- **GIVEN** a spawned long-lived service loop where an internal deadline
  would terminate the service under test
- **WHEN** the site is marked `// allow-test-wait: <reason>`
- **THEN** the reason is non-empty, references the ADR-0069 R1
  service-loop exception, and the owning test bounds its readiness
  assertions and teardown

#### Scenario: no behavior drift in passing tests

- **GIVEN** a test containing a converted loop that previously passed
- **WHEN** the bounded version runs and readiness arrives normally
- **THEN** the test still passes, with the loop exiting through its
  original success path

### Requirement: Unbounded-wait lint resolves aliased and glob-imported paths

The `lint-unbounded-wait` detector SHALL classify bounding timeout
calls and unbounded wait/spawn calls regardless of import form:
fully-qualified paths, single-segment imported names, function aliases,
module aliases used as qualified-call prefixes, transitive
alias-of-alias imports, and glob-imported names (including glob-derived
qualified prefixes such as `use tokio::*; task::spawn(…)` and
glob-derived prefixes inside alias targets such as `use tokio::*; use
task::spawn as s;`). Leading-colon absolute paths (`::tokio::…`) SHALL
resolve literally, bypassing alias expansion, per Rust absolute-path
semantics. Name resolution SHALL collect the set of plausible readings
scope-first: only a namespace-KNOWN binding terminates resolution —
a local item in the syntactic value category (`fn`, `const`,
`static`, tuple-struct/unit-struct constructors; named-field structs
and enums have no value-namespace callable and are excluded) terminates
single-segment value lookups, and a type/module-namespace item
(`mod`, `struct`, `enum`, `union`, `trait`, `type`) terminates
qualified first-segment lookups. An explicit IMPORT's namespace is
not determinable syntactically, so an import hit SHALL add its
reading(s) — same-scope same-name imports union, never overwrite —
and the walk SHALL continue through same-scope glob roots and outer
scopes (a type-only import must not mask a value reading from a glob
or an outer import). A glob root contributes a candidate and the walk
continues outward because a glob may not export the name. Top-level
fn-body `use` statements and item statements follow the same rules
within the fn-body scope; local bindings
(let / closure / for / if-let / match-arm patterns, and nested-block
`use` statements and item statements) contribute NON-TERMINAL
candidates, with sibling conflicts unioned (never overwritten) — a
late or nested local binding SHALL NOT suppress detection of an
awaited import call elsewhere in the fn. Same-scope imports binding
one name in different namespaces SHALL union their readings as
candidates (never overwrite). Absolute import targets (`use ::tokio::…
as t;`) and `extern crate … as …;` aliases SHALL be collected with
their absolute semantics preserved and SHALL be immune to alias
rewriting. The literal
qualified path SHALL be a fallback reading only when the first segment
resolves through no binding at all (an aliased first segment — e.g.
`use crate::fake as tokio;` — shadows the extern-crate name). Matching
SHALL be class-aware: a wait/spawn target SHALL match when any
candidate hits. Boundedness SHALL follow precedence rules over
provenance-tagged candidates (Named / Glob / Literal / Local;
bare-name artifacts are detection aids, never resolutions): (rule 1)
a Named candidate that is a bounding target bounds when it originates
from the fn-body top scope or a module scope (nested-block Named
readings only block, never bound), no other Named candidate, no Local
reading, and no glob candidate in a scope
INNER to the named reading exists; (rule 2, explicit scope
relaxation) a Literal candidate that is a bounding target bounds when
no Named candidate and no Local reading exists — glob candidates do
not block (a glob displaces an extern reading only by exporting a
same-named module; identity re-exports are benign, non-identity
masquerade is adversarial and corpus-zero); (rule 3) when every
candidate is glob-derived, a singleton target bounds. A named
non-target candidate, two conflicting named candidates, a Local
reading, an inner-scope glob against rule 1, or no target candidate
SHALL NOT bound and SHALL NOT suppress a wait finding. Only a
namespace-known value item binding SHALL terminate a single-segment
value lookup; no import and no other local binding SHALL terminate it
(a local can never be a path prefix, so value-namespace readings never
affect qualified first segments). Transitive alias expansion SHALL terminate
on repeated leading alias names (growing suffix cycles such as
`a → b::x` with `b → a::y`). The ratchet ceiling SHALL land at exactly
395 for this change — the 394 baseline plus ONE new true finding from
the fixed false-negative class (an awaited `TcpStream::connect` through
a named import, previously matched literally and missed), inventoried
in the ratchet file with a dated justification — and SHALL never rise
for any other reason.

#### Scenario: module-aliased timeout bounds inner waits

- **GIVEN** a test fn with `use tokio::time as clock;` and an awaited
  wait inside the future argument of
  `clock::timeout(d, async { rx.recv().await })`
- **WHEN** the detector scans the file
- **THEN** no unbounded-wait finding is reported for the inner wait

#### Scenario: module-aliased spawn await is detected

- **GIVEN** a test fn with `use tokio::task as task;` and an awaited
  `task::spawn(work())` call
- **WHEN** the detector scans the file
- **THEN** an unbounded-wait finding is reported for the awaited spawn

#### Scenario: transitive alias chain resolves to the tokio deadline

- **GIVEN** a test fn with `use tokio::time as clock;` plus
  `use clock::timeout as t;` and an awaited wait inside `t(d, fut)`
- **WHEN** the detector scans the file
- **THEN** no finding is reported (the chain expands to
  `tokio::time::timeout`)

#### Scenario: growing alias cycle terminates resolution

- **GIVEN** imports forming a suffix-growing alias cycle
  (`use m1::a as b;` / `use m2::b as a;`-style leading-name cycle) and
  a call through one of the aliases
- **WHEN** the detector expands the path
- **THEN** expansion stops at the repeated leading name, no candidate
  matches a bounding target, and inner waits are reported
  (conservative direction)

#### Scenario: glob-derived qualified prefix is detected

- **GIVEN** a test fn with `use tokio::*;` and an awaited
  `task::spawn(work())` call
- **WHEN** the detector scans the file
- **THEN** an unbounded-wait finding is reported (the glob root expands
  the `task` prefix to `tokio::task`)

#### Scenario: glob-imported timeout bounds loop subtrees

- **GIVEN** a test fn with `use tokio::time::*;` (no competing provider
  of the name anywhere in scope) and an await-carrying `loop` whose
  body calls bare `timeout(d, …)` each iteration
- **WHEN** the detector scans the file
- **THEN** the loop is bounded and no loop finding is reported (the
  singleton glob candidate is unambiguous)

#### Scenario: local shadow beats glob import

- **GIVEN** a test fn with `use tokio::time::*;` and a local
  `fn timeout(…)` binding, calling bare
  `timeout(d, async { rx.recv().await }).await`
- **WHEN** the detector scans the file
- **THEN** the inner `.await` is still reported (the shadowed name is
  not treated as a tokio deadline)

#### Scenario: same-scope explicit import and glob stay ambiguous

- **GIVEN** a test fn importing `timeout` explicitly from a non-tokio
  module in the same scope as a `use tokio::time::*;` glob, awaiting a
  wait inside `timeout(d, fut)`
- **WHEN** the detector scans the file
- **THEN** the inner wait is reported (both readings are kept as
  candidates — the explicit import's namespace is unknown, so the
  glob reading cannot be discarded; ambiguity never bounds)

#### Scenario: type-only import does not mask same-scope glob value

- **GIVEN** a module with `use types::spawn;` (a type-only import of
  that spelling) and `use tokio::task::*;` in the same scope, and a
  test fn awaiting bare `spawn(work())`
- **WHEN** the detector scans the file
- **THEN** the awaited spawn is reported (the named-import hit does
  not terminate; the same-scope glob contributes the
  `tokio::task::spawn` value reading)

#### Scenario: scope-local item shadows glob import

- **GIVEN** a module declaring `fn timeout(…)` alongside
  `use tokio::time::*;` and a test fn in that module calling bare
  `timeout(d, async { rx.recv().await }).await`
- **WHEN** the detector scans the file
- **THEN** the inner `.await` is reported (the explicit local item is
  terminal and wins over the glob in the same scope)

#### Scenario: inner non-matching glob does not suppress outer wait import

- **GIVEN** an outer module scope with `use tokio::task::spawn;`, a
  test fn in an inner module (sees the outer import via `use super::*;`)
  that also glob-imports a non-tokio module (`use
  crate::helpers::*;`), and an awaited bare `spawn(work())` call
- **WHEN** the detector scans the file
- **THEN** the awaited spawn is reported (the reading is ambiguous —
  glob candidate plus outer import — and ambiguity never suppresses a
  wait finding)

#### Scenario: nested block import cannot wrongly bound the fn

- **GIVEN** a module scope importing `timeout` from a non-tokio module,
  a test fn whose body declares `use tokio::time::timeout;` inside a
  nested block only, and an awaited wait inside a bare
  `timeout(d, fut)` call outside that block
- **WHEN** the detector scans the file
- **THEN** the inner wait is reported (the flattened body import is a
  non-terminal candidate; the competing outer binding makes the
  reading ambiguous, and ambiguity never bounds)

#### Scenario: aliased extern name cannot bypass resolution

- **GIVEN** a test fn module with `use crate::fake as tokio;` and an
  awaited wait inside `tokio::time::timeout(d, fut)` (the local alias
  shadows the extern crate name)
- **WHEN** the detector scans the file
- **THEN** the inner wait is reported (the literal path is only a
  fallback reading; the aliased first segment produces the non-target
  candidate `crate::fake::time::timeout`)

#### Scenario: tuple-struct constructor shadows glob import

- **GIVEN** a module declaring `struct timeout<D, F>(D, F);` alongside
  `use tokio::time::*;` and a test fn in that module calling bare
  `timeout(d, async { rx.recv().await }).await`
- **WHEN** the detector scans the file
- **THEN** the inner `.await` is reported (the value-namespace constructor
  is a tracked local item and terminates resolution before the glob)

#### Scenario: top-level fn-body import and outer import stay ambiguous

- **GIVEN** a module with `use tokio::task::spawn;`, a test fn whose
  body top level declares `use crate::helpers::spawn;` and awaits bare
  `spawn(work())`
- **WHEN** the detector scans the file
- **THEN** an unbounded-wait finding is reported (imports are never
  terminal — the body reading and the outer tokio reading both remain
  candidates, and ambiguity never suppresses a wait finding)

#### Scenario: conflicting sibling block imports stay ambiguous

- **GIVEN** a test fn where one nested block declares
  `use tokio::time::timeout;` and a sibling block declares
  `use crate::helpers::timeout;`, with an awaited wait inside a bare
  `timeout(d, fut)` call in the fn body
- **WHEN** the detector scans the file
- **THEN** the inner wait is reported (both readings are kept as
  candidates; ambiguity never bounds)

#### Scenario: type alias does not suppress value-namespace call

- **GIVEN** a module with `type spawn = ();` alongside
  `use tokio::task::spawn;` and a test fn awaiting bare `spawn(work())`
- **WHEN** the detector scans the file
- **THEN** the awaited spawn is reported (the type-namespace alias does
  not terminate the value-namespace lookup)

#### Scenario: nested block glob import is detected

- **GIVEN** a test fn with a nested block containing
  `use tokio::task::*;` and an awaited bare `spawn(work())` inside that
  block
- **WHEN** the detector scans the file
- **THEN** the awaited spawn is reported (the nested glob root
  contributes the `tokio::task::spawn` candidate)

#### Scenario: glob-derived prefix inside an alias target resolves

- **GIVEN** a test fn module with `use tokio::*;` and
  `use task::spawn as s;` (the `task` prefix is glob-derived) and an
  awaited `s(work())` call
- **WHEN** the detector scans the file
- **THEN** the awaited spawn is reported (expansion branches through
  the glob root: `s` → `task::spawn` → `tokio::task::spawn`)

#### Scenario: leading-colon absolute path bypasses aliases

- **GIVEN** a test fn module with `use crate::fake as tokio;` and an
  awaited wait inside `::tokio::time::timeout(d, fut)`
- **WHEN** the detector scans the file
- **THEN** no finding is reported (the absolute path resolves literally
  to the tokio deadline; the alias does not intercept it)

#### Scenario: enum name does not suppress value-namespace call

- **GIVEN** a module declaring `enum spawn { A }` alongside
  `use tokio::task::spawn;` and a test fn awaiting bare `spawn(work())`
- **WHEN** the detector scans the file
- **THEN** the awaited spawn is reported (the enum name is type
  namespace only; the value-namespace call is the imported spawn)

#### Scenario: named-field struct does not suppress value-namespace call

- **GIVEN** a module declaring `struct spawn { x: u32 }` alongside
  `use tokio::task::spawn;` and a test fn awaiting bare `spawn(work())`
- **WHEN** the detector scans the file
- **THEN** the awaited spawn is reported (a named-field struct has no
  value-namespace constructor; the call is the imported spawn)

#### Scenario: late local binding does not suppress earlier detection

- **GIVEN** a test fn importing `tokio::task::spawn`, awaiting bare
  `spawn(work())` early in the body, with a later
  `let spawn = helper_fn;` binding
- **WHEN** the detector scans the file
- **THEN** the awaited spawn is reported (the local binding is a
  non-terminal candidate; it cannot suppress the import reading for
  the earlier call)

#### Scenario: same-name dual-namespace imports keep both readings

- **GIVEN** a module with `use tokio::task::spawn;` and
  `use types::spawn;` (a type-only import of the same spelling) and a
  test fn awaiting bare `spawn(work())`
- **WHEN** the detector scans the file
- **THEN** the awaited spawn is reported (both same-scope readings are
  kept; the type-only import does not overwrite the callable one)

#### Scenario: absolute import target is immune to alias rewriting

- **GIVEN** a module with `use crate::fake as tokio;` and
  `use ::tokio::time::timeout as t;` and a test fn with an awaited
  wait inside `t(d, fut)`
- **WHEN** the detector scans the file
- **THEN** no finding is reported (the absolute target resolves to the
  real `tokio::time::timeout`; the local `tokio` alias cannot rewrite
  an absolute leading segment)

#### Scenario: extern crate alias resolves qualified calls

- **GIVEN** a module with `extern crate tokio as runtime;` and a test
  fn awaiting `runtime::task::spawn(work())`
- **WHEN** the detector scans the file
- **THEN** an unbounded-wait finding is reported (the extern-crate
  alias resolves the prefix to the absolute `::tokio` root)

#### Scenario: named tokio import bounds despite same-scope glob

- **GIVEN** a test module with BOTH `use tokio::time::timeout;` and
  `use super::*;` in the same scope and a test fn whose await-carrying
  `loop` calls bare `timeout(d, …)` each iteration
- **WHEN** the detector scans the file
- **THEN** the loop is bounded and no finding is reported (the named
  target reading wins by same-scope explicit-beats-glob precedence;
  the glob-derived candidate does not block bounding)

#### Scenario: qualified tokio deadline bounds despite glob in scope

- **GIVEN** a test fn in a module with any glob import (`use
  super::*;` or an extern glob like `use streaming::*;`) and an
  awaited wait inside the future argument of a fully-qualified
  `tokio::time::timeout(d, async { … })`
- **WHEN** the detector scans the file
- **THEN** no finding is reported (the extern reading of the qualified
  path is a target and no named binding displaces it; a glob cannot
  shadow an extern-crate name without exporting it)

#### Scenario: inner-scope glob blocks the named rule

- **GIVEN** an outer scope with `use tokio::time::timeout;`, a test fn
  in an inner module that glob-imports its parent (`use super::*;`)
  where the parent exports a same-named helper `timeout`, and an
  awaited wait inside a bare `timeout(d, fut)` call
- **WHEN** the detector scans the file
- **THEN** the inner wait is reported (a glob candidate inner to the
  named reading displaces it in Rust; rule 1 refuses to bound)

#### Scenario: local binding blocks bounding beside a named import

- **GIVEN** a test fn with `use tokio::time::timeout;` and a local
  `let timeout = helper;` binding, awaiting a wait inside a bare
  `timeout(d, async { rx.recv().await })` call
- **WHEN** the detector scans the file
- **THEN** the inner `.await` is reported (the Local reading is a
  plausible resolution and blocks every bounding rule)

#### Scenario: deeper nested glob blocks the named rule

- **GIVEN** a test fn where one nested block declares
  `use tokio::time::timeout;`, a DEEPER nested block declares
  `use crate::helpers::*;` (a glob whose parent exports a same-named
  helper), and an awaited wait inside a bare `timeout(d, fut)` call in
  the deeper block
- **WHEN** the detector scans the file
- **THEN** the inner wait is reported (the glob candidate's recorded
  block depth is greater than the named reading's; rule 1 refuses to
  bound)

#### Scenario: nested-block named import alone does not bound outside its block

- **GIVEN** a test fn where one nested block declares
  `use tokio::time::timeout;` and an awaited wait sits inside a bare
  `timeout(d, fut)` call OUTSIDE that block, with no other provider of
  the name
- **WHEN** the detector scans the file
- **THEN** the inner wait is reported (a nested-block Named reading
  never establishes boundedness; its block-local visibility cannot be
  confirmed for the call site)

#### Scenario: qualified alias immune to value shadow

- **GIVEN** a test fn with `use tokio::time as clock;`, a local
  `let clock = …` binding, and an awaited wait inside
  `clock::timeout(d, fut)`
- **WHEN** the detector scans the file
- **THEN** no finding is reported (a local cannot be a path prefix; the
  qualified call still denotes the tokio deadline)

#### Scenario: ratchet lands at exactly 395 with one inventoried new finding

- **GIVEN** the pre-change detector reports 394 unadjudicated waits
  across the scanned trees
- **WHEN** the alias/glob resolution fix lands and
  `cargo xtask lint-unbounded-wait` runs
- **THEN** the count is exactly 395 at that landing — the precedence
  rules relieve the 108 glob-ambiguity over-reports measured under
  the pure singleton rule while suppressing nothing the base detector
  reported (later tightenings — per-site loop bounding, inline-closure
  analysis — lower the live ceiling below this point-in-time figure;
  see the ratchet file for the current count)
  (verified by a base-vs-new finding-list diff on the same tree: +1
  site, 0 removals), and the single new site is the inventoried true
  finding (awaited `TcpStream::connect` through
  `use tokio::net::TcpStream;`, previously missed by literal matching);
  the ceiling raise 394 to 395 carries the dated justification in the
  ratchet file; any further deviation is adjudicated per ratchet
  convention before landing

### Requirement: No sleep-as-sync in test bodies

A test SHALL NOT use a fixed sleep as a synchronization point. When a
test needs state that another task produces asynchronously, it SHALL
wait on an observable state (a `wait_until`-style barrier with a
deadline) instead of assuming the state after N milliseconds. Post-start
sleeps are vestigial since the rc-w1u9 explicit startup handshake. The
flake class governed here is `sleep-as-sync`. Advisory detection of
sleep calls in test bodies is the contract of the `lint-test-sleep`
capability; this requirement is the design rule that detection serves.

#### Scenario: Readiness waits on observable state

- **GIVEN** a test that starts a consumer or server asynchronously and
  needs it ready before asserting
- **WHEN** the test waits for readiness
- **THEN** it polls or awaits an observable readiness signal under a
  deadline, and no fixed-duration sleep stands between start and
  assertion

#### Scenario: Fixed sleep cannot carry an assertion

- **GIVEN** a test body that contains `sleep(...)` (blocking or async)
  followed by an assertion on asynchronously produced state
- **WHEN** the sleep is the only mechanism that orders the assertion
  after the state change
- **THEN** the test violates this requirement, whatever delay value it
  uses, because the assertion rests on timing rather than observation

#### Scenario: Explicit handshake removes post-start sleeps

- **GIVEN** a component that implements the rc-w1u9 explicit startup
  handshake
- **WHEN** a test starts that component
- **THEN** the test synchronizes on the handshake signal and needs no
  post-start sleep

### Requirement: No free-port probing for test addresses

Test infrastructure SHALL NOT select a network address through
bind, inspect, close, and rebind (the `port-toctou` flake class). The
component that owns the bind SHALL accept port zero, retain the live
listener, and report its bound address through a production or
operator-facing API. A child process MAY bind port zero and report the
address to its parent. A reservation socket is not an ownership
handoff. The staged-listener contract that implements this rule is the
`staged-listener-binding` capability (ADR-0070). Named exceptions carry
their own bd issues (rc-1dgvg in-lib residue, rc-s7dyw
external-process handoff) plus ADR-0070's reserved-address and
oneshot-placeholder exceptions.

#### Scenario: Staged listener replaces the free-port probe

- **GIVEN** an inbound component under test that needs a loopback
  address
- **WHEN** the test provisions that address
- **THEN** the component binds `{host}:0`, the live listener is staged
  through the ADR-0070 surface, and the test reads the bound address
  from that surface — the port is never read from a socket that is then
  closed and rebound

#### Scenario: Child process binds and reports

- **GIVEN** a test that exercises an external process which owns its
  listener
- **WHEN** the process starts
- **THEN** it may bind port zero and report the bound address to its
  parent through an explicit handoff, and the parent uses the reported
  address directly

#### Scenario: Exceptions are named and tracked

- **GIVEN** a call site that cannot yet stage its listener (in-lib
  residue or external-process handoff)
- **WHEN** it remains on a legacy pattern
- **THEN** the exception is one of the ADR-0070 named exceptions and an
  open bd issue tracks its conversion

### Requirement: Real loopback servers for outbound HTTP client tests

A test of outbound HTTP client behavior SHALL use a real loopback
server that implements the connection semantics the scenario requires
(prefer axum, Hyper, or wiremock; `oneshot` only for server-handler
behavior below the network boundary). Raw TCP is allowed only for
malformed-message, framing, disconnect, and other protocol-fault
tests. A scenario that exercises connection reuse (redirects,
keep-alive, pooling) SHALL drive a server with a complete request loop
for persistent connections. One-response-and-close semantics are
permitted only in single-transaction scenarios where no reuse can
occur. This closes the `pooled-race` flake class: a pooled client never
races a server-side FIN on a connection it is about to reuse. Consumer
readiness in the shared test harness — registry-poll readiness with a
bounded budget and registry-mutation serialization — is the contract
of the `http-test-harness` capability; the loopback-server obligation
above is this capability's rule.

#### Scenario: Pooled reuse is served by a complete request loop

- **GIVEN** an HTTP client under test that pools connections and a
  scenario that issues a second request over the same connection (for
  example after a redirect)
- **WHEN** the pooled client reuses the connection
- **THEN** the loopback server runs a complete request loop and serves
  the second request on that connection, so the reuse never meets a
  server-side close

#### Scenario: One-response-and-close stays single-transaction

- **GIVEN** a raw-TCP or minimal server that closes after its first
  response
- **WHEN** a test uses it
- **THEN** the scenario issues exactly one request per connection and
  asserts no connection reuse, so the close cannot race a second
  request

#### Scenario: Raw TCP is reserved for protocol faults

- **GIVEN** a test that needs malformed messages, framing errors, or
  intentional mid-connection disconnects
- **WHEN** the test builds its server
- **THEN** raw TCP is permitted as a protocol-fault scenario, and the
  test states the fault it produces explicitly

#### Scenario: Readiness comes from the registry, not a probe

- **GIVEN** a staged listener and a spawned consumer in the shared
  harness
- **WHEN** the test waits for readiness
- **THEN** readiness follows the `http-test-harness` capability's
  registry-poll readiness contract within its bounded budget, rather
  than any TCP probe sent by the test

### Requirement: Guarded process-environment mutation in tests

A test SHALL inject configuration directly when the API permits it. A
test OF process-environment behavior SHALL run in a dedicated child
process with an explicit environment. In-process mutation of the
process environment is a documented legacy exception: it SHALL use the
canonical RAII guard (`camel_component_api::test_support::EnvGuard`,
behind the `test-support` feature), one process-wide lock, and SHALL
restore the prior value — or absence — on drop. Ad-hoc per-crate env
locks (`camel-config` `env_lock`, `camel-bench` `ENV_LOCK`,
`camel-cli` `TRUSTSTORE_ENV_LOCK`) SHALL NOT be used by new or migrated
test code. Async or multi-threaded mutation is forbidden unless all
readers and writers are proven to use that same lock (the
`global-state` flake class). Lock poisoning SHALL NOT cascade: the
guard's lock acquisition resumes from the poisoned mutex. Reader tests
that must observe ambient-controlled configuration SHALL take the same
lock via `EnvGuard::acquire()` for the duration of the read. The
guard's module docs SHALL state the safety posture without overclaim:
all Rust-side participants are serialized by the guard's lock;
non-Rust (libc/FFI) environment readers cannot be excluded in a
multithreaded test process — that residual is the documented, accepted
limitation of the legacy exception (rc-99d5 R4 as amended: "narrows
but is not hermetic") — and the mitigation hierarchy is injection
first, out-of-process for environment-behavior subjects, guarded
in-process mutation last.

#### Scenario: Direct injection wins

- **GIVEN** a component API that accepts configuration values as
  parameters or builders
- **WHEN** a test needs those values set
- **THEN** the test injects them through that API and does not touch
  the process environment at all

#### Scenario: Environment-behavior tests run out of process

- **GIVEN** a test whose subject is how code reads the process
  environment (variable presence, precedence, escaping)
- **WHEN** the test sets those variables
- **THEN** it runs in a dedicated child process with an explicit
  environment, so no other test in the binary observes the mutation

#### Scenario: Legacy in-process mutation restores prior value

- **GIVEN** an in-process test that must mutate an environment variable
  under the documented legacy exception
- **WHEN** the mutation begins
- **THEN** the canonical RAII guard holds one lock, sets the value, and
  restores the prior value — or absence — on drop; every Rust-side
  reader or writer of that variable in the same process is synchronized
  by that lock, and non-Rust (libc/FFI) environment readers are
  explicitly documented as the residual, accepted limitation of the
  exception (rc-99d5 R4 as amended: "narrows but is not hermetic")

#### Scenario: Single canonical guard across crates

- **GIVEN** test code in camel-config, camel-dsl, camel-http,
  camel-bench, camel-cli, camel-test, or camel-core that mutates the
  process environment
- **WHEN** the mutation happens
- **THEN** it goes through `camel_component_api::test_support::EnvGuard`
  and no crate-local env-lock duplicate remains in migrated code

#### Scenario: Reader test survives hostile ambient value

- **GIVEN** the camel-config profile-loading cluster (rc-yzpb: its
  `from_file` reader used to follow the ambient `CAMEL_PROFILE` left by
  a sibling test and fail "Unknown profile: production" on
  `[default]`-only configs), a hostile ambient value of
  `CAMEL_PROFILE=production` held by the canonical guard for the whole
  test, and the original deterministic assertion of
  `test_from_file_resolves_placeholders_in_components_and_beans`
- **WHEN** the config loads through the existing explicit-profile entry
  point `from_file_with_profile(path, Some("default"))`, whose explicit
  selection takes precedence over the ambient variable
- **THEN** the original assertions pass verbatim — routes default,
  `base_url`, `plugin`, and `token` placeholder fallbacks resolve —
  decided by explicit profile selection plus guard serialization and
  not by the hostile ambient value

#### Scenario: Multi-key mutation shares one guard

- **GIVEN** a test that needs several environment variables set for one
  scenario
- **WHEN** the test mutates them
- **THEN** all mutations happen on one guard instance via the chaining
  mutators, so nested or repeated lock acquisition cannot self-deadlock

### Requirement: Runner pollution hygiene in test execution

A test SHALL NOT leak child processes, bound listeners, or firewall
state beyond its own execution (the `runner-pollution` flake class).
Teardown SHALL be bounded and SHALL reap or abort everything the test
spawned; a test that spawns long-lived service loops bounds every
readiness assertion and bounds teardown. Test-suite invocations on
shared runners run under resource scopes so orphaned processes are
collected when a run ends, and an orphan count of zero after a run is
the pass condition.

#### Scenario: Teardown reaps what the test spawned

- **GIVEN** a test that spawns child processes or service tasks
- **WHEN** the test finishes (pass or fail)
- **THEN** teardown joins or aborts every spawn under a deadline and no
  process from the test outlives it

#### Scenario: Scope collection catches orphans

- **GIVEN** a hung or killed test run inside a resource scope
- **WHEN** the scope ends
- **THEN** the scope's collector terminates the run's remaining
  processes, so later runs on the same runner start clean

#### Scenario: Zero-orphan pass condition

- **GIVEN** a full test battery on a shared runner
- **WHEN** the battery completes
- **THEN** an orphan-process count of zero for the battery's known
  process names is required to call the run clean

### Requirement: Quarantine registry for confirmed flaky tests

Normal CI MAY retry a test for diagnosis only, and a pass-on-retry
KEEPS the gating job red (`flaky-result = "fail"` semantics). A
confirmed flaky test MAY enter a checked-in quarantine registry. Each
registry entry SHALL name the exact test ID, a bd issue, an owner, and
an ISO expiry date. A gating xtask lint SHALL reject missing,
malformed, or expired entries. A separate non-gating job MAY run
quarantined tests with retries. Maximum quarantine lifetime is 14
days. `#[ignore]` and test-name suffixes are not quarantine
mechanisms; the `ignore-test-policy` closed vocabulary (ADR-0054)
governs `#[ignore]` and is unchanged by this requirement.

#### Scenario: Pass-on-retry stays red

- **GIVEN** a gating job where a test fails and then passes on retry
- **WHEN** the job reports its verdict
- **THEN** the job is red, because a retry-pass does not clear a gating
  failure

#### Scenario: Registry entry carries the full contract

- **GIVEN** a confirmed flaky test accepted into quarantine
- **WHEN** its registry entry is written
- **THEN** the entry names the exact test ID, an open bd issue, an
  owner, and an ISO expiry date at most 14 days ahead

#### Scenario: Gating lint rejects bad entries

- **GIVEN** a quarantine registry containing an entry that is missing a
  field, malformed, or past its expiry date
- **WHEN** the gating lint runs
- **THEN** it fails the gate and names the offending entry

#### Scenario: Quarantined tests keep running off-gate

- **GIVEN** tests with live quarantine entries
- **WHEN** CI runs the separate non-gating job
- **THEN** the quarantined tests execute with retries so their health
  stays observable without blocking the gate

#### Scenario: Ignore is not quarantine

- **GIVEN** a flaky test someone marks `#[ignore]` or renames with a
  suffix instead of registering it
- **WHEN** that change is reviewed against this requirement
- **THEN** it does not satisfy quarantine, because only a registry
  entry with the full field contract and expiry constitutes quarantine

### Requirement: No unguarded env mutation in test scope

The `cargo xtask lint-no-env-mutation-unguarded` gate SHALL fail when
`env::set_var` or `env::remove_var` appears in a test-scope file
(`tests/` directory, `*_tests.rs` / `test_*.rs` filename, or a file
containing a `#[cfg(test)]` module) outside the canonical guard's own
source, unless that exact site carries an adjacent
`env-guard-exception: <non-empty reason>` marker. Each marker SHALL
adjudicate one site. A checked-in ledger SHALL seed the ratchet with
one entry per file: the marked-site count at migration-complete
snapshot plus its adjudication summary. The gate SHALL fail when a
file's marked count exceeds its ledger entry, and SHALL fail when it
falls below the entry until the entry is lowered in the same change —
ledger entries SHALL never increase. The gate SHALL be wired into CI
next to `lint-no-free-port` and registered in the AGENTS.md
`## QUALITY GATES` block.

#### Scenario: Raw mutation in test scope fails the gate

- **GIVEN** a test-scope file calls `std::env::set_var` directly with
  no adjacent marker
- **WHEN** `cargo xtask lint-no-env-mutation-unguarded` runs
- **THEN** the gate exits non-zero and names the file and line

#### Scenario: Marker without reason fails the gate

- **GIVEN** a raw site carries an `env-guard-exception:` marker whose
  reason is empty
- **WHEN** `cargo xtask lint-no-env-mutation-unguarded` runs
- **THEN** the gate exits non-zero and names the file and line

#### Scenario: Guarded mutation passes

- **GIVEN** a test-scope file mutates the environment only through
  `camel_component_api::test_support::EnvGuard`
- **WHEN** `cargo xtask lint-no-env-mutation-unguarded` runs
- **THEN** the gate passes with no marker and no ledger entry needed
  for the file

#### Scenario: Adjudicated exception stays within its seed

- **GIVEN** a test-scope file whose ledger entry seeds N marked sites
- **WHEN** the file gains an (N+1)th raw site, marked or unmarked
- **THEN** the gate exits non-zero: an unmarked site fails the marker
  rule, and a marked site exceeds the never-increasing ledger entry

#### Scenario: Removing residuals lowers the seed

- **GIVEN** a migrated-away site drops a file's marked count below its
  ledger entry
- **WHEN** `cargo xtask lint-no-env-mutation-unguarded` runs before the
  entry is lowered
- **THEN** the gate exits non-zero until the same change lowers the
  entry, keeping the ratchet monotone toward zero

#### Scenario: Gate is registered and wired

- **GIVEN** the repository CI workflow and AGENTS.md gate registry
- **WHEN** either is inspected after this change
- **THEN** `cargo xtask lint-no-env-mutation-unguarded` appears in both,
  adjacent to the existing `lint-no-free-port` and
  `lint-no-raw-http-test-server` gates

### Requirement: Unbounded-wait lint candidate machinery stays finite, deduplicated, and leak-free

The `lint-unbounded-wait` resolver SHALL keep its candidate machinery
faithful to the finite-cheap-branch-product contract established by the
aliaswait change: alias expansion and the candidate union SHALL be
consistent with the reading-set semantics, so lint verdicts never depend
on recomputation artifacts or union duplicates, while the existing
nested-block candidate union (canon: sibling-block readings union,
never overwrite) is preserved unchanged.

Alias expansion within one `expand_readings` invocation SHALL memoize
per visited-state: results SHALL be keyed by the expansion path together
with the branch-local visited set (a result is a function of both, because
cycle truncation depends on visited-set membership, not visit order),
lookups SHALL be served from that memo at every recursion depth, and the
memo SHALL stay local to a single expansion call (never shared across
test fns, whose import chains differ). A chain of repeated identical
named-multimap edges SHALL expand in call count linear in the chain
length (instrumented count, not wall-clock), not exponentially; the same
expansion path under different visited sets SHALL be keyed — and thus
computed — independently when the visited sets change its cycle-truncation
behavior; in particular, within one expansion, the same path visited
under two different visited sets whose cycle outcomes differ SHALL
yield each set's own truncated readings (a path-only cache would
collapse them and lose readings).

The candidate walk SHALL dedup identical readings at every exit,
including terminal early-returns: candidates SHALL be deduplicated by
path together with provenance kind (Named / Glob / Literal / Local /
BareArtifact) and the Named body-scope flag, with the scope depth
excluded from identity (depth encodes scope position, not reading
identity) and the greatest (innermost) depth retained for the
depth-bearing kinds. Shadow-duplicate imports — the same name
re-imported to the same target in nested module scopes or bound twice
in one scope — SHALL yield one candidate per distinct reading, so rule 1
can bind for identical readings, qualified by its existing guards (a
Local reading still blocks; the Named reading must originate from the
fn-body top scope or a module scope; a glob strictly inner to the Named
reading still blocks). Two conflicting (different-path) named candidates
SHALL still refuse to bind.

Direct `use` items of an inline `mod` declared inside a test fn body
SHALL be excluded from the fn-wide candidate set: such imports bind only
within their mod, and admitting them to the fn-wide expansion walk
(which consults the nested-body scopes first) would let a mod-local
alias masquerade as an enclosing binding and suppress a real unbounded
wait. This exclusion is scoped to inline-module `use` items only; the
existing union of sibling-block and nested-fn-block readings is
unchanged. (The nested-body collector's asymmetry — mod-interior uses
unrecorded — is the accepted limitation; recording them into the
fn-wide walk would create the masquerade above.)

#### Scenario: Repeated identical edges expand in linear call count

- **GIVEN** a synthetic import multimap chain of 12 scopes where each
  name carries two literally identical edges to the next name (the
  same-scope duplicate shape behind `use m::a2 as a1; use n::a2 as a1;`
  when both re-exports expand to the same target string)
- **WHEN** the alias expansion runs with an invocation-local instrumented
  `expand_inner` call counter (per-thread, reset at the expansion entry,
  so concurrent tests never cross-count)
- **THEN** the call count is bounded by a small linear function of the
  chain length (pre-fix behavior is exponential, ~2^chain-length), the
  expanded reading set equals the reading set of an equivalent short
  chain, and a reconvergence fixture within ONE expansion (edges
  `r → [a, x]`, `a → x`, `x → a`, expanding `r::t`) yields both
  readings `{a::t, x::t}` — the path `x::t` is computed under visited
  `{r, a}` (truncating to `a::t`) and under visited `{r}` (truncating
  to `x::t`), each keyed independently; a path-only cache would serve
  the first result for both visits and yield `{a::t}` only

#### Scenario: Shadow-duplicate aliased timeout still bounds

- **GIVEN** a test fn nested one module deep where both the outer and
  the inner module scope alias `tokio::time::timeout` to the same
  local name, and an inner wait is wrapped in that aliased timeout
- **WHEN** the detector adjudicates the wait site
- **THEN** no unbounded-wait finding is reported (the two identical
  Named readings dedup to one candidate carrying the innermost depth,
  satisfying rule 1's single-Named check together with its existing
  guards: no Local reading, Named origin from fn-body top or a module
  scope, and no strictly-inner glob)

#### Scenario: Conflicting aliased timeout targets still refuse to bound

- **GIVEN** the same nesting where the outer scope aliases
  `tokio::time::timeout` and the inner scope aliases a non-target path
  to the same local name
- **WHEN** the detector adjudicates a wait site wrapped in that name
- **THEN** the unbounded-wait finding is still reported (two
  different-path Named readings are conflicting candidates and never
  bound)

#### Scenario: Mod-local alias does not leak into enclosing resolution

- **GIVEN** a root test fn that aliases a crate helper
  (`use helpers::timeout as tt;`, the helper being a non-bounding
  wrapper) and whose body also declares an inline mod aliasing
  `tokio::time` over the same leading segment
  (`mod inner { use tokio::time as helpers; }`)
- **WHEN** the detector adjudicates the wrapped wait
  (`tt(d, async { rx.recv().await }).await`)
- **THEN** the unbounded-wait finding for that `recv().await` site is
  still reported — the mod-local alias MUST NOT rewrite the
  `helpers::timeout` reading into `tokio::time::timeout`, which would
  let rule 1 suppress this real unbounded wait

