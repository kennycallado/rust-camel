## MODIFIED Requirements

### Requirement: Boolean language conditions use predicate evaluation

A language completion condition in the aggregator SHALL compile through the
language `Predicate` contract and evaluate with `Predicate::matches`, so a
non-boolean script result SHALL be a type error and every evaluation error
SHALL propagate. An `Expression` result SHALL NOT be coerced with `as_bool`.
When route provenance is attached by the constructing compiler, the
evaluation failure SHALL surface as `ExpressionFailed` per the "Aggregator
completion-predicate errors carry trusted diagnostics" requirement in this
capability; without route provenance (direct `AggregatorService::new` /
`try_new` callers outside route compilation) the failure SHALL keep the
legacy `ProcessorError` shape.

#### Scenario: completion predicate is strict

- **GIVEN** an aggregator `PredicateExpr` whose Simple source is
  `${body} == 'DONE'`
- **WHEN** the predicate evaluates against an exchange
- **THEN** it SHALL compile as a predicate and match only when the comparison
  is true

#### Scenario: non-boolean predicate result errors

- **GIVEN** an aggregator `PredicateExpr` whose source evaluates to a string
- **WHEN** the predicate evaluates
- **THEN** the step SHALL return `Err` — `CamelError::ExpressionFailed`
  carrying the condition's language, the owning route id, the
  `aggregate#{index}` step id, verb `aggregate`, and class `type-mismatch`
  when route provenance is attached; the legacy
  `Err(CamelError::ProcessorError)` carrying the language's type-mismatch
  text remains the shape on the no-provenance fallback path. In neither case
  SHALL the result be `Ok(false)`

## ADDED Requirements

### Requirement: Aggregator completion-predicate errors carry trusted diagnostics

An aggregator `PredicateExpr` completion-condition evaluation failure SHALL
surface as `CamelError::ExpressionFailed` — carrying the condition's language,
the owning route id, the `aggregate#{index}` step id, the `aggregate` verb, and
the language error's `ExpressionErrorClass` — by mapping through the trusted
`EvalMeta` path (`to_expression_failed`) whenever the constructing compiler
provided route provenance.

On the embedded path (the aggregator is a route pipeline step) the failure
SHALL behave like any other route exception for `do_try`/`on_exception`
matching. On the split-processing path (a top-level aggregate served by the
split forward loop) the typed failure SHALL be delivered verbatim through the
envelope reply path (the existing `send_reply_or_b_prime` sites); the owning
route's error-handler matching SHALL NOT be introduced there, and this
requirement SHALL NOT modify the existing split-path transport semantics.

No exchange payload value SHALL appear in any rendered detail of the MAPPED
`ExpressionFailed` (existing language-error redaction rules apply). The
no-provenance fallback (direct `AggregatorService::new` / `try_new` callers
outside route compilation) SHALL keep the legacy `ProcessorError` behavior,
including its existing message shape, unchanged.

The language evaluation-failure counter SHALL count an aggregator
completion-predicate `ExpressionFailed` exactly once when it surfaces at the
route step loop's failure arm — the canonical surfacing semantics apply, and
the two recovery shapes are distinguished: a failure caught and handled by an
enclosing `do_try` BEFORE reaching that arm is not counted; a failure that
reaches the arm IS counted there (the record happens before route-level
`on_exception` handler recovery is invoked), so handler recovery afterwards
never re-counts it. On the embedded path that arm is the existing counting
site (unchanged). On the split-processing path the failure never enters a
step loop, so the split forward loop's submission-failure site counts it
once — recording before the reply is delivered — labeled with the owning
route id.

Non-predicate completion failures (`Size`, `Timeout`, closure `Predicate`)
and aggregator bucket/dedup/ordering semantics SHALL NOT change.

#### Scenario: Non-boolean completion predicate fails with typed diagnostics

- **GIVEN** an aggregate step whose completion predicate evaluates a
  non-boolean result (strict-bool type mismatch) on a route with an id
- **WHEN** an exchange is submitted to the aggregator
- **THEN** the surfaced error SHALL be the `ExpressionFailed` variant with the
  route id, the `aggregate#{index}` step id, verb `aggregate`, the condition's
  language, and class `type-mismatch`; the rendered error SHALL NOT contain
  the exchange body value

#### Scenario: Split-pipeline aggregate shares the diagnostics and counts once

- **GIVEN** a started route whose top-level aggregate step is served through
  the split-processing pipeline, with a capturing metrics collector attached
- **WHEN** an exchange is dispatched into the route and the aggregator's
  completion predicate evaluates a non-boolean result (evaluation failure)
- **THEN** `language_eval_failures_total` SHALL have been recorded exactly
  once, labeled with the owning route id, the condition's language, verb
  `aggregate`, and class `type-mismatch`

#### Scenario: No route provenance keeps the legacy fallback

- **GIVEN** an aggregator service constructed directly without route
  provenance (bench/test caller) whose completion predicate evaluates a
  non-boolean result
- **WHEN** the predicate fails evaluation
- **THEN** the failure SHALL remain `ProcessorError` and SHALL name the
  type-mismatch in its message
