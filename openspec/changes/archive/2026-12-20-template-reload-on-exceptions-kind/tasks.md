# Tasks: template-reload-on-exceptions-kind

## camel-dsl

### Task 1.1: Reclassify TemplateReload as deliberately unmatchable in compile.rs

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified — doc comment + test module only; vocabulary array and `exception_kind_matches` arms untouched)

**Steps:**
1. In the `supported_exception_kinds()` doc comment (~:1345-1380): delete the paragraph
   "Deferred (pending bd decision, rc-5u8co): `TemplateReload` is raised on the lifecycle-command
   path…". Insert in its place the audited-exclusion paragraph:
   `TemplateReload` is excluded (audited rc-u5wt1): no BUILT-IN route error handler receives it
   as `TemplateReload`. Its surviving raise sites are control-plane —
   endpoint creation (`camel-template/src/component.rs:103` limits resolve), the route-start
   lifecycle build (`camel-template/src/lifecycle.rs:85-109`: `root.rs:74,79,146` entry resolve,
   then `open_root`/`build_snapshot`/`TemplateSet::compile` `.map_err(CamelError::from)`), and
   registry reload via the `ReloadTemplates` lifecycle-command path
   (`camel-component-api/src/template_reload.rs:237,249` through the runtime-bus intercept
   `runtime_bus.rs:286-303`, also fed by the hot-reload watcher `reload_watcher.rs:412`, whose
   `bounded_dispatch` timeout at `reload_watcher.rs:612-624` is logged and continues). The
   per-exchange render path deliberately maps `TemplateReloadError::Render` to
   `CamelError::ProcessorError` (`camel-template/src/producer.rs:162`, pinned by
   `producer_leaves_body_on_render_error`); exchange-time dynamic-endpoint creation drops the
   construction error (`endpoint_resolver_factory.rs:46-59`) and WASM host endpoint creation
   translates it (`host_functions.rs:115-120,191-196`) rather than delivering it. Custom
   processors may surface any variant per the public
   `Processor` contract, so the claim is scoped to built-in paths. This classification satisfies
   the canon inventory rule (`openspec/specs/dsl/spec.md` "on_exceptions exception-kind vocabulary
   coverage"; scenario "intentionally unmatchable kinds stay rejected" pins this kind as rejected).
   Also reword the doc-comment intro (~:1346-1351): "the startup fail-fast variants" → "the
   startup fail-fast variants plus audited control-plane-only raises (`TemplateReload`)", so the
   intro no longer claims `STARTUP_UNMATCHABLE_VARIANTS` holds only startup variants.
2. Same doc comment, `Transaction` paragraph: reword "was moved OUT of `DEFERRED_VARIANTS` by
   sqltrans-exec step 3" to not name the deleted constant — "was promoted into the vocabulary by
   sqltrans-exec step 3" — keeping the S2b runtime-path note.
3. Test module (~:3560-3750): move `"TemplateReload"` from `DEFERRED_VARIANTS` (~:3582) into
   `STARTUP_UNMATCHABLE_VARIANTS` (~:3568), keeping both lists sorted; delete the now-empty
   `DEFERRED_VARIANTS` constant AND its doc comment (~:3576-3581). Widen `STARTUP_UNMATCHABLE_VARIANTS`'s doc comment: the set holds
   startup fail-fast variants AND audited control-plane-only variants (raised outside the
   data-plane pipeline, so an `on_exceptions` clause could never fire).
4. Remove every remaining `DEFERRED_VARIANTS` reference: the disjoint-union guard sum and message
   (~:3630, ~:3636), the entry-validation chain (~:3658-3661), and the negative pins in
   `classification_table_pins_business_variant` (~:3682), the Transaction promotion test (~:3711),
   and `all_camel_error_variants_includes_with_cleanup` (~:3737). Update guard/comment wording that
   still lists "DEFERRED_VARIANTS" as a bucket name, and align any "deferred-pending-decision"
   prose with canon wording (matchable / intentionally unmatchable) so the classification table
   keeps satisfying the `dsl/spec.md` inventory-coverage requirement. The two prose spots to name
   explicitly: the guard comment ~:3624 ("…the deferred set…") and the Transaction-test comment
   ~:3698-3701 ("…the deferral list no longer carries it…").
5. Rename `test_compile_error_handler_startup_and_deferred_kinds_still_rejected` →
   `test_compile_error_handler_unmatchable_kinds_still_rejected`; update its comment: TemplateReload
   is excluded by audit (control-plane-only raise sites), not deferred. Also update its panic
   message (~:4598): "startup/deferred kinds must stay rejected" → "unmatchable kinds must stay
   rejected". Inside the loop, ADD two assertions per kind (the existing test only checks the
   generic phrase and list heading): (a) the diagnostic names the rejected kind —
   `display.contains(&format!("unknown exception kind '{kind}'"))`; (b) the rejected kind is
   absent from the parsed supported list — take the substring after `"supported kinds:"`,
   split on `", "`, `trim_start()` EACH entry (the first carries a leading space), and assert no
   trimmed entry equals `kind`.
6. In `ensure_known_exception_kind_invalid` (~:6095): add
   `assert!(matches!(ensure_known_exception_kind("TemplateReload"), Err(CamelError::Config(_))));`
   with a one-line comment citing the audited exclusion (variant-exact, not just `.is_err()`).
7. Update the stale comment in `every_supported_exception_kind_matches_some_error` (~:4256-4258):
   "deferred (TemplateReload)" → "audited control-plane-only (TemplateReload)". Its assertions
   (`!supported_exception_kinds().contains(&"TemplateReload")` and the `!exception_kind_matches`
   pin) stay as-is — they are the runtime face of the canon scenario "intentionally unmatchable
   kinds stay rejected" (`openspec/specs/dsl/spec.md:889-895`).

**Tests:** (executable spec — existing suite, updated pins)
- `test_exception_kind_vocabulary_classification_guard`: existing test → run as-is → green with
  `TemplateReload` hitting `STARTUP_UNMATCHABLE_VARIANTS` exactly once (hits == 1 for all 33
  variants; no `DEFERRED_VARIANTS` bucket remains).
- `test_compile_error_handler_unmatchable_kinds_still_rejected`: existing loop over
  `["ConfigValidation", "EndpointUri", "HostCapability", "TemplateReload"]` →
  `compile_error_handler(..on_exceptions kind..)` → `Err`; per added step-5 assertions the
  display contains `unknown exception kind '<kind>'` (rejected name IN the diagnostic) and the
  `", "`-split list after `"supported kinds:"` has no entry equal to `<kind>` (rejected name OUT
  of the supported list).
- `ensure_known_exception_kind_invalid`: extended as step 6 → `ensure_known_exception_kind("TemplateReload")`
  returns `Err(CamelError::Config(..))`.
- `every_supported_exception_kind_matches_some_error`: existing pins for TemplateReload stay green
  (kind absent from vocabulary; `exception_kind_matches("TemplateReload", CamelError::TemplateReload(..))`
  is false via the catch-all arm).

**Acceptance:**
- `cargo test -p camel-dsl --lib compile::` green; full `cargo test -p camel-dsl --lib` green;
  lane command `cargo test -p camel-dsl` green (integration surface untouched by this change —
  verified no TemplateReload/DEFERRED_VARIANTS references under `crates/camel-dsl/tests/` — so the
  lane is expected green without new coverage).
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` green; `cargo fmt --check --all` green.
- Production code untouched, machine-checked, DUAL-SIDE. Baseline = `HEAD:$F` (the worker starts
  with compile.rs unedited), edited = working tree. Compute the boundaries on EACH side
  separately — old hunk coordinates index the BASELINE file, new coordinates index the EDITED
  file. Recipes (run against `git show HEAD:"$F"` for the `0`-suffixed values and against the
  working tree for the `1`-suffixed values):
  `FN=$(grep -n "^fn supported_exception_kinds" <file> | cut -d: -f1)`;
  `A_START=$(awk -v fn="$FN" 'NR<fn && /^\/\// { if (NR - prev != 1) start = NR; prev = NR } END { print start }' <file>)`
  (start of the contiguous `///` run ending directly before the fn; verified on baseline:
  A_START=1344, FN=1381);
  `B_START=$(grep -n '^mod tests' <file> | head -1 | cut -d: -f1)` (baseline: 3051; anchor on
  `mod tests`, NOT on `#[cfg(test)]` — several attribute markers exist, only one opens
  `mod tests`). Regions per side: comment block `[A_START, FN-1]`, test module
  `[B_START-1, EOF]` (EOF = total line count of that side). Then for each
  `git diff -U0 -- "$F"` header `@@ -a,n +b,m @@`: every OLD line `a..a+n-1` must lie inside a
  BASELINE region and every NEW line `b..b+m-1` inside an EDITED region. `n=0` (pure insertion)
  has no old side and `m=0` (pure deletion) has no new side — the non-empty side is still
  checked, so deleting a vocabulary entry FAILS via its old coordinates even though it
  contributes no new-side lines and the shifted edited comment block would cover that line
  number. Loop prints `HUNK OUTSIDE WRITABLE REGIONS: line <n>` on violation and `SCOPE-OK`
  otherwise; acceptance requires output exactly `SCOPE-OK`.
- `grep -nE "DEFERRED_VARIANTS|deferred set|deferral list|startup/deferred" crates/camel-dsl/src/compile.rs`
  returns nothing.

- [x] 1.1

## docs

### Task 1.2: Replace deferred-TemplateReload note in error-handling guide

**Files:**
- `docs/src/concepts/error-handling.md` (modified — one sentence)

**Steps:**
1. In section "Unmatchable startup error kinds" (~:310-317): replace "`TemplateReload` is deferred
   pending a lifecycle-path decision." with: "`TemplateReload` is likewise unmatchable (audited):
   no built-in route error handler receives it as `TemplateReload` — the surviving raise sites are
   control-plane (endpoint creation, the route-start lifecycle build, the reload lifecycle
   command), while the exchange-time paths that construct it (dynamic endpoint creation, WASM
   host calls) discard or translate it, and the per-exchange render path surfaces
   `CamelError::ProcessorError`."

**Tests:** (executable spec)
- `grep -n "deferred" docs/src/concepts/error-handling.md` → no TemplateReload-related "deferred"
  remains (other "deferred" uses, if any, are unrelated).

**Acceptance:**
- Section-scoped machine checks (scan ends at the NEXT `### ` heading — same level, not the
  sibling sections that follow):
  `awk '/^### Unmatchable startup error kinds/{f=1; print; next} f && /^### /{exit} f' docs/src/concepts/error-handling.md | grep -icE "deferred"` → 0;
  the same awk range contains the new "likewise unmatchable" sentence (→ ≥1 hit).
- `git diff --name-only -- docs/` shows only `docs/src/concepts/error-handling.md` (compare
  against THIS task's starting state — `git stash list`/index untouched, compile.rs and plan
  artifacts excluded by the path scope).

- [x] 1.2
