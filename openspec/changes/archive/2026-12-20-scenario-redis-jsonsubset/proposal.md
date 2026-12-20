# Proposal: scenario-redis-jsonsubset

## Why

A `jsonSubset` cell in a redis `validate` expectation loads without error but can
never match: redis cells project through the RESP value law to strings, numbers,
and null — never JSON objects — and `json_subset` (camel-matchers) compares an
object pattern against a non-object cell by equality, so it is always false. The
author sees an opaque cell-free mismatch at runtime instead of a clear diagnostic
(bd rc-s29sp; docs corrected by rc-bdgwt, behavior decision pending). This is a
silently-dead assertion: the scenario fails with a generic mismatch while the
author believes the matcher is comparing JSON content.

## What Changes

- **Decided: reject at parse time.** The redis expectation grammar
  (`camel-integration-test`, `document/redis_target.rs`) rejects a `rows` cell
  whose single matcher key is `jsonSubset` at document load — whatever the
  payload, including `null` — with a `doc-validation` error naming the action
  index, the row index, the cell index, and the remedy (`equals`/`contains`/
  `regex` against the JSON text).
- Probe-proven crate note: the order attributed the scenario grammar to
  `camel-cli`; the redis validate grammar actually lives in
  `camel-integration-test` (camel-cli only shells the run). The change touches
  `camel-integration-test` ONLY — narrower than the order's pre-approved
  camel-matchers fallback.
- Docs: `docs/src/testing/scenario-redis.md` states the old silent behavior;
  update to the load-time rejection.
- Spec: MODIFIED delta on `integration-tier` "Redis state assertion" (adds the
  load-time rejection + one scenario; all 53 existing scenarios preserved).

Explicitly excluded: `jsonSubset` on sql/surreal row cells (their cells can
hold objects — SQL decodes JSON blobs, Surreal projects objects — so the verb
is meaningful there; both stay out of scope), camel-matchers semantics,
camel-cli code.

## Acceptance criteria

- A scenario document with a `jsonSubset` redis cell fails at load with exit 2,
  `doc-validation`, naming the action index, the row, the cell, and the remedy
  verbs (`equals`, `contains`, `regex`) — including the `jsonSubset: null`
  payload form.
- A redis cell using `equals` with the JSON text still loads (and the existing
  partner-body control `expect_reply_json_subset_on_direct_body` stays green —
  unchanged grammar elsewhere).
- `cargo test -p camel-integration-test` green; existing parse tests unchanged
  and green.

## Risk budget

Low: one parse-time rejection in one grammar function + tests + docs + spec
delta. No runtime, matcher, or cross-crate behavior changes.

Bd: rc-s29sp.
