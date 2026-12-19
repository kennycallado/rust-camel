# Design: aliaswait-memo-dedup

## Audit (findings → mechanism)

All sites are in `scripts/xtask/src/lint_unbounded_wait.rs` (xtask dev-tool;
bd `rc-jto7c`; deferred findings from landed `d1f61ba1`).

### 1. The expand memo is a no-op

`expand_readings` (L619) builds `memo: HashMap<String, Vec<(String, Option<usize>)>>`
and `visited: HashSet<String>`, then calls `expand_inner` (L646) with an empty
`visited`. Inside `expand_inner`:

- L655 serves lookups: `memo.get(path)` — but see below; the memo is empty.
- L667 cycle-truncates when `visited.contains(leading)`.
- L692–701 each named-multimap target branch recurses with
  `branch_visited = new_visited.clone()` — **non-empty** at every recursive
  call (it contains at least the current leading segment).
- L776 inserts only `if visited.is_empty()` — true only for the root call,
  and the root call is the sole such call; nothing runs after its insert.

Therefore no lookup is ever served: every recursive branch recomputes. With a
named-multimap fan-out (same name bound to the same target in two scopes, or
two re-exports expanding to one path), the same `(path, visited)` suffix is
re-expanded once per arriving path: a chain of L duplicated bindings costs
~2^(L+1) `expand_inner` calls. The archived tasks.md-5 mandates "Deduplicate
and memoize within a single expansion call (`HashMap` local to the
`expand_readings` invocation — never a cache shared across test fns, whose
chains differ) so the branch product stays finite and cheap", and the archived
design.md hardening paragraph names "candidate deduplication and
**visited-state memoization** per expansion". The memo result of a branch is
a function of the *branch-local* visited set (cycle truncation depends on it),
so a path-only key is unsound — the `visited.is_empty()` guard was the
workaround for exactly that, and it degenerated into the no-op.

**Fix.** Key the memo by the full expansion context:
`HashMap<(String, Vec<String>), Vec<(String, Option<usize>)>>` where the
second element is the sorted visited set. Look up at entry; insert after
computing (unconditionally — the key already distinguishes cycle contexts);
keep the early cycle-truncation return before any insert (O(1) recomputation,
not worth a key). Memo stays local to one `expand_readings` call (tasks.md-5:
never shared across fns). Memory is bounded by the distinct `(path, visited)`
pairs actually computed — strictly less than the recomputation replaced.
Doc comments on `expand_readings`/`expand_inner` updated to state keying;
the L773–775 "only memoize root-context" comment is removed with the guard.

**Test.** Invocation-local instrumented counter: a `thread_local!`
`Cell<u64>` incremented at `expand_inner` entry and reset at
`expand_readings` entry (the invocation boundary), so concurrent tests on
separate threads never cross-count. Fixture built from synthetic
`Imports` maps (not parsed source): a chain of L=12 scopes where each
`named` entry holds **two literally identical edges** (`a<i>` →
`a<i+1>` twice — the same-scope multimap shape `use m::a2 as a1;
use n::a2 as a1;` only when both re-exports expand to the same string;
synthetic edges make the repetition unambiguous). At level i both
branches recurse with the same `(path, visited)` → the second is a memo
hit. Pre-fix ≈ 2^13 = 8192 calls; post-fix ≈ 3L. Assert
`calls <= 4*L + 32` (linear-ish bound; deterministic instrumented
count, no wall-clock). Also assert the expanded readings equal the
small-L result (correctness alongside cheapness), and assert the
**reconvergence discriminator** within ONE expansion (edges
`r → [a, x]`, `a → x`, `x → a`, expanding `r::t`): the correct result
is `{a::t, x::t}` because `x::t` is computed twice under different
visited sets (`{r,a}` truncating to `a::t`; `{r}` truncating to
`x::t`) — a path-only cache serving the first result for both visits
yields `{a::t}` only, so the assertion pins visited-state keying, not
merely the cycle check.

### 2. `candidates()` unions without dedup

`candidates()` (L930) walks `non_terminal_locals` → `body_nested` scopes →
`body_top` (prov depth 500) → chain scopes innermost-first (`prov_depth =
len − rev_index`, larger = inner), pushing via `push_scope_readings` (L838):
named bindings push one candidate per multimap target reading
(`Provenance::Named { depth, from_body_top_or_chain }`); globs push
`Provenance::Glob { depth }`. Nothing dedups. Duplicate shapes:

- **Cross-scope shadow-duplicates:** `mod tests { use tokio::time::timeout
  as tt; mod deep { use tokio::time::timeout as tt; … } }` — two `Named`
  candidates, identical path, depths differing only by scope index.
- **Same-scope multimap duplicates:** `use a::timeout as tt; use b::timeout
  as tt;` where both re-exports expand to `tokio::time::timeout` — two
  `Named` candidates with **identical** `(path, provenance)`.

Rule 1 (L1096) requires `named.len() == 1`; with a duplicate present it
refuses to bind and a genuinely bounded wait is **over-reported** as
unbounded. Canon `test-determinism` requires only that "*two conflicting*
named candidates … SHALL NOT bound" — identical readings are not conflicting;
the dedup aligns implementation with canon.

**Fix.** Dedup the candidate list at **every** exit of `candidates()` —
both terminal early-returns (after the body_top scope, L967–968; after a
chain scope, L985–986) and the final return — via one helper, since
identical readings may straddle the terminal boundary. Identity key:
`(path, provenance discriminant, from_body_top_or_chain)` — **depth
excluded** — with the **greatest (innermost) depth retained** for the
depth-bearing kinds (`Named`, `Glob`). First-occurrence-wins is not
innermost: `body_nested` scopes iterate in visit order (outer blocks
before deeper blocks), and glob products carry the emitting scope's
depth, so the first candidate for an identity can be the outermost.
Retaining the maximum depth preserves the strictly-inner glob check:
rule 1 blocks only on globs strictly inner to the innermost surviving
binding, which is the binding the compiler uses. Depth exclusion is the
point: it encodes scope position, not reading identity. Different-path
readings are never collapsed (conflicting candidates still block rule 1,
canon scenario "two conflicting named candidates"). `Named`-from-
`body_nested` (`from=false`) vs `body_top`/chain (`from=true`) stay
distinct — nested-block Named readings only block, never bound — and the
rule-1 promise after dedup remains qualified by its existing guards: no
Local reading, Named originates from fn-body top or a module scope, and
no strictly-inner glob. `Glob` duplicates collapse the same way (rule 3's
singleton check sees one candidate for one effective reading).

**Test.** Regression test with the cross-scope shape: a `tt`-aliased
`timeout` bounding an inner `recv().await` — `findings(src)` empty; fails
before the fix (finding reported), passes after. Companion negative kept:
two *different* alias targets still over-report (ambiguity refuses to bind).

### 3. `BodyNestedCollector` misses uses in mods — **documented limitation (parked)**

`BodyNestedCollector::visit_block` (L1273) collects `Stmt::Item(Item::Use)`
from nested blocks (depth > 0). `visit_item` (L1393) descends into
`Item::Fn` and `Item::Mod` (depth += 1) but the `Item::Mod` arm collects
nothing — `Item::Use` inside the mod's content falls to `_ => {}`. The
asymmetry is real but **recording the mod's imports is the wrong fix**:

- **Leaking is unsound, not just imprecise.** `expand_inner` consults
  `body_nested` FIRST (L681). Feeding a mod-in-fn's aliases into the
  fn-wide expansion lets them rewrite the leading segments of *enclosing*
  readings the compiler cannot produce. Adversarial shape (from spec
  review): a root test with `use helpers::timeout as tt;` (a crate
  helper that does not enforce a deadline) plus a mod-in-fn
  `mod inner { use tokio::time as helpers; }` — the leaked alias rewrites
  the `helpers::timeout` reading into `tokio::time::timeout`, inherits
  `tt`'s eligible Named provenance, and rule 1 then **suppresses a real
  unbounded wait** (false negative). The status quo (unrecorded) never
  invents readings.
- **No beneficiary in scan scope.** The only code that can legitimately
  see the mod's imports is inside the mod, and nested fns are out of
  scan scope (`WaitFinder::visit_item_fn` skips nested fn items), so
  recording them cannot fix any missed detection either.
- **Proper isolation is a redesign.** Resolving mod-local imports only
  for code lexically inside the mod means threading per-scope context
  through the whole resolver — far beyond a dev-tool precision fix for
  a corpus-zero shape (bd: "Correctness unaffected; dev-tool blast
  radius").

**Disposition (mission-order option: "park it as a documented
limitation — justify").** Keep `BodyNestedCollector` as-is for mod
interiors; document the limitation in the module doc (Resolution
section); note the deferral on bd `rc-jto7c`. The exclusion is scoped
to DIRECT `use` items of inline mods declared in the test fn body only
— the existing union of sibling-block and nested-fn-block readings
(canon-required) is untouched. Pin the *sound* half with a regression
test on the adversarial no-leak shape: the wrapped `recv().await`
**stays reported** — this fails if anyone later "fixes" the collector
by leaking mod scopes into `body_nested`. (The symmetric fact — uses
in fn-in-mod-in-fn bodies ARE collected via their blocks — is an
accepted approximation, unchanged, and outside this exclusion.)

**Test.** `findings(src)` non-empty for the adversarial shape above
(`tt(d, async { rx.recv().await }).await` where `tt` is a non-bounding
crate helper and only a mod-in-fn aliases `tokio::time` over
`helpers`); fails before any hypothetical leaking change, passes
unchanged now (pins current, sound behavior).

## Archived-change invariants pinned (do not drift)

- `ratchet-unbounded-wait.max` ceiling is **0** (landed 395 per the
  archived design's ceiling gate, driven to 0 by `7e6e106d0` "bound
  unbounded waits and ratchet the ceiling to zero"). Must not change:
  fixes (1) and (3) are perf/precision; fix (2) only *reduces* false
  positives; `cargo xtask lint-unbounded-wait` must stay at 0 findings.
- Three precedence rules, namespace-aware termination, cycle truncation
  emission (`(path, None)`), and per-call memo scope stay intact.
- `cargo test -p xtask` (AGENTS.md lane row) must stay green — existing
  aliaswait tests pin module-aliased/transitive/glob readings.

## Approach

Single phase, two edits + tests in one file (`lint_unbounded_wait.rs`),
one parked limitation (documented in the module doc and on bd), spec
delta ADD-only in `test-determinism`, docs touched only where the
module doc claims memo/dedup/collector behavior. Order of work: memo
(1) → dedup (2) → no-leak regression + limitation doc (3), each test
written first (memo/dedup tests fail pre-fix), then the full xtask
suite and lint gates.

## Affected crates

- `xtask`: `scripts/xtask/src/lint_unbounded_wait.rs` only (plus its
  module doc paragraph and the new spec delta under `openspec/`).

## Architecture boundaries

Dev-tool lint internals; no Runtime / DSL / Components / Services /
Languages / Functions surface touched. No public API outside the xtask
binary's lint module (all edited items are module-private).

## Alternatives considered

- **Path-only memo + keep `visited.is_empty()` guard:** rejected —
  unsound under branch-local cycle truncation (the archived design's
  warning); would keep the no-op for non-root lookups.
- **Dedup by exact `(path, provenance)` including depth:** rejected —
  cross-scope shadow-duplicates differ only in depth, so rule 1 would
  still refuse to bind; the over-report persists (the bd's headline case).
- **Dedup first-occurrence-wins:** rejected (spec review round 0) —
  first occurrence is not innermost: `body_nested` iterates outer
  blocks before deeper ones and glob products carry the emitting scope's
  depth; greatest-depth retention is required to preserve the
  strictly-inner glob check.
- **Dedup inside `push_scope_readings` per scope:** rejected — misses
  cross-scope duplicates, which is the reported shape.
- **Dedup only consecutive duplicates (`Vec::dedup_by`):** rejected —
  interleaved `Glob`/`Named` pushes can separate identical readings,
  and the terminal early-returns would bypass it.
- **Record mod-in-fn uses into `body_nested`:** rejected (spec review
  round 0) — leaks mod-local aliases into enclosing expansion (the
  fn-wide walk consults `body_nested` first), inventing readings the
  compiler cannot produce and suppressing real unbounded waits (false
  negatives); the only legitimate consumers (code inside the mod) are
  out of scan scope. Documented limitation instead, pinned by the
  no-leak regression test.
- **Isolate mod-local imports per scope in the resolver:** rejected for
  this change — requires threading per-scope context through the whole
  expansion walk; a redesign disproportionate to a corpus-zero dev-tool
  shape. Candidate for a future change if a corpus shape ever needs it.
