# Proposal: builder-error-handler-binding

## Why

bd rc-bahee (found by mission 710 in `examples/convert-body-to` Route 4): a
builder-authored route with `.error_handler(ErrorHandlerConfig::log_only()...)`
logs **"Exchange failed with no error handler configured"** on a failing step,
so the route looks like its configured handler never reached the pipeline.

Mission 715 probed this before designing (behavioral probes, one run):

- **Probe A (binding decision):** builder route + failing step +
  `dead_letter_channel("mock:dlc")` ⇒ the exchange **reaches the DLC**
  (`dlc_received=1`). The builder path **binds** route-level handlers.
- **Probe B (symptom):** builder route + failing step + `log_only()` with a
  matching `on_exception` clause ⇒ the exact string
  "Exchange failed with no error handler configured" fires
  (`generic_line_hits=1`) **even though the handler is bound**.
- **Probe C (control):** the same route with **no** handler ⇒ the string
  **never** fires; the default is the consumer's own failure record
  ("direct consumer pipeline error").

Static trace agrees: the only definition of that string is
`crates/camel-processor/src/error_handler.rs:1028` inside `send_to_handler`,
reachable **only** through handler-dispatch machinery that exists when a
handler IS configured. The defect is therefore **not a binding drop**: it is
the producer-less dispatch record mislabeling a *configured, log-only,
propagate-with-no-delegate* handler as "no error handler configured" — at
ERROR level, which is how mission 710 read it as a binding failure.

## What Changes

- `crates/camel-processor/src/error_handler.rs`: the producer-less arm of
  `send_to_handler` records the truth — the configured handler has no
  delegate for this error — instead of claiming no handler is configured.
  Level (ERROR), structured `error` field, and the business-error
  suppression at that site stay exactly as they are.
- **No binding change** on any authoring surface: builder, declarative YAML
  and canonical `RouteDefinition` all converge on one binding point
  (`RouteDefinition.error_handler` → `build_managed_route` /
  `build_eh_config_pipeline`). Probes prove builder binding works; the
  declarative scenarios already pass. New tests PIN all three surfaces.
- `openspec/specs/error-handler`: ADD two requirements (binding on every
  authoring surface; truthful producer-less dispatch record). No MODIFIED
  requirements — no existing scenario is dropped.
- **No error-handler semantics change** (retry, dispositions, DLC,
  `use_original_message` untouched). The example is untouched.

Affected crates: `camel-processor` (one log record), `camel-test`
(new regression tests). Affected bd: `rc-bahee`.

## Acceptance criteria

- Builder route + failing step + `log_only()` + matching clause ⇒ no record
  contains "Exchange failed with no error handler configured"; a truthful
  dispatch record appears; the error still propagates to the caller.
  **Red on main today** (probe B evidence).
- Builder route + failing step + DLC handler ⇒ exchange reaches the DLC
  (probe A: already true on main; pinned).
- Canonical `RouteDefinition::with_error_handler` + failing step + DLC ⇒
  reaches the DLC (pinned).
- Declarative YAML + failing step + DLC ⇒ reaches the DLC; all existing
  declarative scenarios stay byte-identical and green.
- Route with no handler ⇒ keeps today's default (consumer failure record;
  the false line absent); the business-error pin at
  `camel-test/tests/business_error_policy_test.rs:624` stays true.

## Risk budget

- One log record changes text. Acceptable: the only test touching that
  string asserts its ABSENCE for business errors (stays true); no test or
  doc pins the old text positively.
- Out of bounds: touching `examples/convert-body-to`, error-handler
  disposition/retry/DLC policy, `route_compiler_ext.rs` binding structure,
  `.opencode/*`, `.github/*`, `flake.nix`, ADRs.
