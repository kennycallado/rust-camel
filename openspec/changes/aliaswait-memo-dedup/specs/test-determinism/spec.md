## ADDED Requirements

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
