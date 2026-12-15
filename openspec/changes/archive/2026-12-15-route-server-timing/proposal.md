# Proposal: route-server-timing

## Why

Two tests in `crates/camel-cli/tests/compiled_artifact_test.rs` assert
wall-clock budgets against a variable machine and fail under load, not under
a code change (bd **rc-vviig** and **rc-rgq6h**, both p2, siblings, same
`route_server` timing family; the test file was unmodified by both changes
under test when the flakes fired):

- `route_server_drains_inflight_request`: "in-flight request must complete
  200 with a slow-pong body inside the drain budget, got None" — failed in a
  202.3 s full-target run against 146.9 s on a clean rerun; isolated reruns
  pass (4.2 s / 9.0 s / 16.3 s). `got None` conflates several failure paths,
  so which cliff fired in the wild is unproven; two fixed deadlines are the
  candidates (probe evidence in design.md): the flow's HTTP probe `http_get`
  carries a fixed **5 s read timeout** covering the route's delay step
  (raised to 10 s by this change), and the artifact's drain budget rides the production default of 10 s
  (`drain_timeout_ms`, camel-config) — an exchange stretched past 10 s after
  SIGTERM is dropped by design. Under full-target parallel load either
  deadline can surface as `None`.
- `route_server_second_signal_force_exits`: "exit 0 means the force-exit arm
  never fired". Boot-stretch timing: the INT+TERM pair is delivered after
  observing the earliest boot marker; under parallel load, marker-observation
  lag and shell preemption between the two `kill` builtins can push the
  second signal past the force-exit guard window (the guard task lives only
  across teardown — `run.rs:629-639`, aborted once shutdown completes). An
  exit 0 for that late pair is correct production behavior for a violated
  precondition; late delivery is the CANDIDATE explanation (reproduced
  harness-side under constructed load: 2 misses in 19 squeezed family runs,
  exact ticket signature), not a proof that the original misses were
  harness-only — a lossy guard would produce the same exit 0. The fix makes
  the delivery window deterministic with a test-only boot latch held until
  both signals are witnessed on test-only tokio listeners (design.md
  §Chosen fix) — no retry, so any exit 0 under the guaranteed precondition
  fails when observed.

Both tests prove real, normative contracts (openspec `cli-compile`
"Long-running route-server artifacts": "First signal drains gracefully and
exits 0", "Second signal force-exits during teardown"). No wall-clock number
appears in the spec — the drain requirement is stated against "the
configured drain budget", a config knob. Fix the budgets and the race
discipline, not the assertions' meaning.

## What Changes

- Test-only, one file: `crates/camel-cli/tests/compiled_artifact_test.rs`.
- Drain test: configure the drain budget through the sanctioned
  embedded-config surface (`camel compile --config Camel.toml`,
  `drain_timeout_ms`) instead of relying on the default 10 s, size the
  request probe's read timeout and completion waits above that budget, and
  PROVE the scenario ordering: the delay rises to 25 s
  (`SLOW_DELAY_MS`, sized by the e_opus consumer-timeout ruling to sit
  between the observed 16.39 s clean-run pipeline-lag max and
  camel-http's hard 30 s `CONSUMER_REQUEST_TIMEOUT`) and the flow
  requires the artifact's own `Received SIGTERM` timestamp to fall inside
  the delay window after `slow-enter`, so a stale marker can never let an
  idle shutdown pass as a drain proof. All
  assertions stay: 200 + `slow-pong` body, exit 0, exact completed report.
  A dropped request still fails (probe returns `None` → `Ok(other)` arm).
- Force-exit test: a test-only boot latch that deterministically holds the
  artifact child at the existing boot marker until BOTH signals have been
  witnessed on test-only tokio listeners (which never consume the
  production streams' notifications), then releases boot. Every assertion
  stays: exit 1, `forcing exit` WARN (captured with a bounded post-exit
  wait), and any confirmed-pair exit 0 fails — no retry (a retry could mask
  an intermittently lossy guard).
- A constructed-load repro recorded BEFORE the fix (iterations + failure
  counts) and re-run after (full mission order deliverable 1).
- Excluded: production shutdown/drain code (the probe shows no production
  bug), the `ArtifactScratch` harness beyond using it, `.github/*`,
  `.opencode/*`, `flake.nix`, ADRs, spec canon (`skip_specs: true` — no
  normative timing contract exists; finding recorded in design.md).

Affected crates: `camel-cli` (tests only).

Spec impact: none — behavior unchanged; no requirement or scenario changes.
No wall-clock budget is normative in `openspec/specs/cli-compile/spec.md`
(the drain scenarios say "inside the drain budget" / "the configured drain
budget", never a number). `skip_specs: true` is set in `.openspec.yaml`.

## Acceptance criteria

- Repro evidence with counts: constructed-load iterations BEFORE the fix
  (drain: `got None` failures; force-exit: exit-0-after-pair failures), and
  after the fix the SAME evidence protocol on the amended code — 23 fresh
  green load runs (3 full-target run-D + 10 family run-A + 10 family
  run-C), every run counts (no discard, no retry), zero
  confirmed-pair exit-0 outcomes, zero boot-latch failures, and zero
  ordering-assertion failures across all logs (grep-verified, not merely
  green final results).
- Failure paths intact: a dropped in-flight request still fails the drain
  test; the second-signal test fails whenever an exit 0 is observed under
  the latch-guaranteed precondition (a removed guard always produces it; a
  lossy guard produces it whenever the loss happens — there is no retry to
  mask either).
- Mission gate table green (order §Gates), exit codes recorded.

## Risk budget

- Acceptable: drain budget through `--config` (the spec's own parameter;
  the env override path is sealed off for artifacts by design —
  `from_file_sealed_ignores_ambient_env_overrides`), generous probe read
  timeout and completion waits sized above the configured budget, a
  test-only boot latch (child-process subscriber wrapper + test-only tokio
  witness listeners, bounded by the child's own 60 s latch timeout and the
  parent's bounded polls).
- Out of bounds: weakened assertions ("at least one", dropped body check),
  sleeps as synchronization, `#[ignore]`, retry loops on the force-exit
  outcome, production signal/drain changes (probe shows none needed),
  touching the `ArtifactScratch` harness.

Bd: rc-vviig, rc-rgq6h
