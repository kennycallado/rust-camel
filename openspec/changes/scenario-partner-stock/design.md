# Design: scenario-partner-stock

## Probe findings (verified on worktree HEAD 25911b9bd)

- `adapters/http.rs:100` — `UNMATCHED_STATUS: u16 = 500`; served by `serve`
  (:1036-1042) as `empty_response(fallback_status.unwrap_or(UNMATCHED_STATUS))`
  when no scripted entry matches with remaining `times` (:1026).
- Consumption: `queue[idx].times -= 1`, entry removed at zero (:1027-1034);
  the lock never spans an await.
- `fallback_status: Option<u16>` (:235) is set only by
  `HttpPartner::start_permissive` (:286); `start(scripted)` passes `None`
  (:274-275). No caller combines scripts with a fallback status.
- Document→wire mapping: `document.rs::partner_scripts_for` (:433-476)
  maps `times: script.times.unwrap_or(1)`; callers:
  `camel-cli/src/commands/test/scenario.rs:312` (`bind_partners`):
  `Some(scripts) → HttpPartner::start(scripts)`, `None → start_permissive(200)`.
- Grammar: `partner_script.rs` raw `times: Option<u64>` (:82), validated to
  `u32` `1..=u32::MAX` (:124-134), error names the entry key via
  `DocError::Partners`; raw stage is `deny_unknown_fields` + camelCase.
- Canon pins the grammar: `openspec/specs/integration-tier/spec.md:404-407`
  — "*`times: N` (integer >= 1, default 1): the entry serves its first N
  matching requests, then is spent*" and :415-417 — the listener serves
  "the unmatched status (500 with an empty body, or the permissive default)".

## Approach

**`times: unbounded`** (one of the two bd branches, deliberately chosen).

New public grammar type in `partner_script.rs`:

```rust
pub enum Times { Finite(u32), Unbounded }   // Copy, PartialEq, Eq
```

- `PartnerScript.times: Option<Times>`; raw stage
  `times: Option<serde_yaml::Value>`; the conversion stage classifies
  null / integer / `"unbounded"` / other: null → None (absent), integer →
  existing 1..=u32::MAX validation → `Finite`, exactly `"unbounded"` →
  `Unbounded`, anything else → load error
  "`times` must be an integer >= 1 or `unbounded`; got `<v>`".
- Wire: `ScriptedResponse.times: Times` (manual `Default` =
  `Finite(1)`); serve treats `Unbounded` as open: the scan keeps
  `s.matches(&wire) && s.times.is_open()`, and consumption decrements only
  `Finite` (`Finite(1)` removes the entry). New method `Times::is_open`.
- Mapping: `script.times.unwrap_or(Times::Finite(1))` — absent still means
  serve once.
- The serve loop already falls through in declaration order, so an unbounded
  entry placed last is a positional fallback carrying full response semantics.

**Per-partner fallback status: not taken.** Justification: (1) threading a
document-declared fallback through construction requires `camel-cli`
`bind_partners` (`scenario.rs:312`) to change — outside the single-crate
constraint; (2) it is subsumed by `times: unbounded` on a matcher-less
final entry, which is stricter (full status+headers+body); (3) the loud 500
default and `start_permissive` API stay untouched. Follow-up (bd) if the
master wants the declarative form.

## XPath-regex doc disposition (bd second half)

Scenario documents never promise XPath matchers: the integration-test crate
has no XPath reference; partner validation matchers are `camel_matchers`
(`equals`/`regex`/... — regex belongs to those, unrelated to XPath).
The XPath-1.0-has-no-regex fact belongs to the XPath language crate:
add one sentence to `crates/languages/camel-language-xpath/CONTEXT.md`
(:27 bullet already says "registers the XPath 1.0 core functions only"):
exact sentence — "XPath 1.0 has no regular-expression functions:
`matches` and `replace` arrive with XPath 2.0 and 3.0, and `sxd-xpath`
implements 1.0 by design; route logic that needs regex must apply it
outside the XPath expression, for example in a script-language step on
the extracted value; scenario validation can use the `regex` expectation
(`camel_matchers::Expectation::Regex`)."
`docs/src/languages/xpath.md` is write-guarded for missions — master item:
mirror the sentence there after merge. (`docs/src/testing/scenario-documents.md`
also mentions `times`; master may add `times: unbounded` there too.)

## Affected crates

- `camel-integration-test`: grammar (`partner_script.rs`), mapping
  (`document.rs`), runtime (`adapters/http.rs`), README `partners:`
  section.
- `camel-language-xpath`: CONTEXT.md one-sentence doc note only (bd request;
  authorized by the mission order's "crate README/CONTEXT is the right home"
  clause). Doc-only, but touching the crate triggers its component lane
  (`cargo test -p camel-language-xpath`) in the local gate sweep.

## Architecture boundaries

Test-harness crate only; no camel-core/component/DSL change. `camel-cli`
compiles untouched: it never reads `.times` (verified by grep), only
`partner_scripts_for`'s `Option<Vec<ScriptedResponse>>` shape, which is
unchanged.

## Alternatives considered

- Per-partner `fallbackStatus` map-form partner entries: rejected above.
- `times: u32::MAX` sentinel: rejected — dishonest count; an explicit enum
  keeps semantics honest and exhaustible-by-inspection.
- New top-level `partnersFallback:` section: rejected — two places declare
  one partner's behavior; grammar churn for a subsumed case.

## Spec delta

`openspec/changes/scenario-partner-stock/specs/integration-tier/spec.md`
MODIFIED `### Requirement: Scripted partner declarations` — extends the
`times` bullet with `times: unbounded`, adds scenarios: unbounded serves
every matching request; unbounded-after-spent-finite keeps serving; bad
`times` scalar is a load error naming key + field. All other scenarios
unchanged. `skip_specs: false`.
