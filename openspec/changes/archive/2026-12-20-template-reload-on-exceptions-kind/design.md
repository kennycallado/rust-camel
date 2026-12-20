# Design: template-reload-on-exceptions-kind

## Probe — `CamelError::TemplateReload` raise/conversion inventory (audited 2026-12-20, main @ 74c6f6ab9)

Method: `grep -rn "TemplateReload" crates --include='*.rs'` (375 hits, 29 files), filtered to
non-test `CamelError::TemplateReload` constructions, `impl From<TemplateReloadError>`, and
`TemplateReloadError` construction/conversion sites in non-test code.

Scope caveat (binding for every claim below): the public `Processor` contract
(`camel-api/src/processor.rs`, canon `openspec/specs/dsl/spec.md:822-824`) permits ANY processor to
return ANY `CamelError` variant per exchange, so a custom processor could hand a `TemplateReload`
value to the route error handler. Every claim here is about BUILT-IN paths: **no built-in raise or
conversion site delivers `CamelError::TemplateReload` unchanged to a built-in route error
handler / `on_exceptions` clause.**

| Site | Mechanism | Plane | Reaches route handler? |
|---|---|---|---|
| `camel-template/src/error.rs:51-53` | `impl From<TemplateReloadError> for CamelError` (uniform conversion) | conversion only | no |
| `camel-template/src/component.rs:103` | `config.limits.resolve()?` in `create_endpoint` → `CamelError::TemplateReload` | startup (endpoint creation) | no |
| `camel-template/src/root.rs:74,79,146` | `CamelError::from(TemplateReloadError::PathEscape(..))` in `resolve_entry*` | route-start lifecycle (`StartupBuildHandle::start`, `lifecycle.rs:85-88`) | no |
| `camel-template/src/lifecycle.rs:97,104,109` | `open_root` / `build_snapshot` / `TemplateSet::compile` failures `.map_err(CamelError::from)` in `StartupBuildHandle::start` | route-start lifecycle | no |
| `camel-template/src/reload.rs:179,181` | `TargetHandle::build()` join error / `.map_err(CamelError::from)` on acquire-compile failure — registry-reload path only (startup uses the inline conversions above) | registry reload | no |
| `camel-component-api/src/template_reload.rs:237` | stale generation guard in `TemplateReloadRegistry::reload_route` | lifecycle command | no |
| `camel-component-api/src/template_reload.rs:249` | reload timeout in `reload_route` | lifecycle command | no |
| `camel-validator/src/compiled.rs:150,153` | `ProtobufReloadTarget::build()` errors (target registered at startup, `camel-validator/src/component.rs:189`; built only by registry reload) | lifecycle reload | no |
| `camel-core/src/hot_reload/adapters/reload_watcher.rs:612,617,624` | `bounded_dispatch` timeout/cancel → caller logs and continues (watcher loop) | hot-reload watcher background | no |

`reload_route` callers (exhaustive): `camel-core/src/lifecycle/application/runtime_bus.rs:286-303`
(`RuntimeCommand::ReloadTemplates` intercept — CLI/HTTP lifecycle command or watcher dispatch;
`reload_watcher.rs:412` constructs the same command). ControlBus start/restart does NOT use
`ReloadTemplates` — it uses route lifecycle commands (`lifecycle/adapters/runtime_execution.rs:21-25,37-42,69-74`,
which erase the original variant into the command result).

### Exchange-time paths that erase the variant (audited, none delivers it to a handler)

- Dynamic routing creates endpoints during an exchange; the construction error is DROPPED
  (`camel-core/src/lifecycle/adapters/endpoint_resolver_factory.rs:46-59`, `Err(_) => return None`).
- WASM host endpoint creation/poll translate construction errors into the WASM host error surface
  (`camel-component-wasm/src/host_functions.rs:115-120,191-196`, `WasmError::ProcessorError`).
- Per-exchange template render maps `TemplateReloadError::Render` to
  `CamelError::ProcessorError` deliberately, bypassing the `From` impl (conversion at
  `camel-template/src/producer.rs:162`, classification arm `:151`, doc comment `:202-208`; pinned by
  `producer_leaves_body_on_render_error` which asserts the error is `ProcessorError` and explicitly
  NOT `TemplateReload`). There is no template consumer render path (no `consumer.rs` in
  camel-template); the component is producer-side (`to:`).

Test-only constructions (`camel-api/src/error.rs`, `camel-cli/src/commands/run_tests.rs`,
`camel-template`/`camel-core` test modules) exercise display/classification, not pipeline raises.

## Decision (for bd rc-u5wt1)

**Option 2 — EXCLUDE.** No built-in path delivers `CamelError::TemplateReload` unchanged to a
built-in route error handler. `TemplateReload` moves from `DEFERRED_VARIANTS` to
`STARTUP_UNMATCHABLE_VARIANTS` (the 24ba1ee9-classification pattern for deliberately unmatchable
kinds), the deferred paragraph in the vocabulary doc comment is replaced by the audited inventory
above (condensed, with the Processor-contract caveat and the erasure paths), and the empty
`DEFERRED_VARIANTS` set is deleted. Vocabulary array and matcher arms stay untouched.

## Approach

1. `crates/camel-dsl/src/compile.rs` vocabulary doc comment (`fn supported_exception_kinds`,
   ~:1345-1380): replace the deferred/`TemplateReload` paragraph with a short audited statement:
   no built-in route error handler receives `TemplateReload` as such — its surviving raise sites
   are control-plane (endpoint creation `camel-template/src/component.rs:103`,
   route-start lifecycle build (`camel-template/src/lifecycle.rs:85-109` incl. `root.rs:74,79,146`),
   registry reload via the `ReloadTemplates` lifecycle-command path
   (`camel-component-api/src/template_reload.rs:237,249` through the runtime-bus intercept
   `runtime_bus.rs:286-303`, also fed by the hot-reload watcher `reload_watcher.rs:412`, whose
   `bounded_dispatch` timeout at `reload_watcher.rs:612-624` is logged and continues); the
   per-exchange render path surfaces `ProcessorError` (`producer.rs:162`, pinned by test), and
   exchange-time dynamic-endpoint creation drops the error (`endpoint_resolver_factory.rs:46-59`),
   so no built-in route error handler observes `TemplateReload` as such. Scope the claim to built-in
   paths (custom processors may surface any variant per the `Processor` contract). Cite canon
   `dsl/spec.md` "on_exceptions exception-kind vocabulary coverage" as the inventory rule this
   classification satisfies.
2. Same doc comment, `Transaction` paragraph: reword "was moved OUT of `DEFERRED_VARIANTS` by
   sqltrans-exec step 3" to not name the deleted constant — "was promoted into the vocabulary by
   sqltrans-exec step 3" — keeping the S2b runtime-path note.
3. Test module (~:3560-3750): add `"TemplateReload"` to `STARTUP_UNMATCHABLE_VARIANTS` (~:3568),
   keeping both lists sorted; delete the now-empty `DEFERRED_VARIANTS` constant. Widen
   `STARTUP_UNMATCHABLE_VARIANTS`'s doc comment: the set holds startup fail-fast variants AND
   audited control-plane-only variants (raised outside the data-plane pipeline, so an
   `on_exceptions` clause could never fire for them on a built-in path).
4. Remove every remaining `DEFERRED_VARIANTS` reference: the disjoint-union guard sum and message
   (~:3630, ~:3636), the entry-validation chain (~:3658-3661), and the negative pins in
   `classification_table_pins_business_variant` (~:3682), the Transaction promotion test (~:3711),
   and `all_camel_error_variants_includes_with_cleanup` (~:3737). Update guard/comment wording that
   still lists "DEFERRED_VARIANTS" as a bucket name. Where prose says "deferred-pending-decision",
   align it with canon wording (matchable / intentionally unmatchable) so the classification table
   keeps satisfying `dsl/spec.md`'s inventory-coverage requirement.
5. Rename `test_compile_error_handler_startup_and_deferred_kinds_still_rejected` →
   `test_compile_error_handler_unmatchable_kinds_still_rejected`; update its comment: TemplateReload
   is excluded by audit (control-plane-only raise sites), not deferred.
6. In `ensure_known_exception_kind_invalid` (~:6095): add
   `assert!(ensure_known_exception_kind("TemplateReload").is_err());` with a one-line comment
   citing the audited exclusion.
7. Update the stale comment in `every_supported_exception_kind_matches_some_error` (~:4256-4258):
   "deferred (TemplateReload)" → "audited control-plane-only (TemplateReload)". Its assertions
   (`!supported_exception_kinds().contains(&"TemplateReload")` and the `!exception_kind_matches`
   pin) stay as-is — they are the runtime face of the canon scenario
   "intentionally unmatchable kinds stay rejected" (`dsl/spec.md:889-895`).
8. `docs/src/concepts/error-handling.md` "Unmatchable startup error kinds" (~:310-317): replace the
   deferred sentence with the decided exclusion (control-plane raise sites; render path maps to
   `ProcessorError`; scoped to built-in paths).

## Affected crates

- `camel-dsl`: doc comment + test-module reclassification (no behavior change).
- `docs` (mdbook source): one paragraph correction.

## Architecture boundaries

DSL-context change only (compile-time kind vocabulary). No Runtime/Component/Service surface touched;
camel-api, camel-core, camel-template, camel-validator, camel-component-api are read-only evidence.

## Spec disposition

`skip_specs: true` (set in `.openspec.yaml`, rationale there and in proposal.md): canon
`openspec/specs/dsl/spec.md` DOES govern this area — the requirement "on_exceptions exception-kind
vocabulary coverage" (~:795-809) requires every variant to be classified as matchable /
intentionally unmatchable / deferred-pending-decision and the guard test to pin the inventory, and
the scenario "intentionally unmatchable kinds stay rejected" (~:889-895) explicitly pins
`kind: "TemplateReload"` as rejected. This change PRESERVES that behavior exactly (rejection by
`ensure_known_exception_kind` unchanged; vocabulary and matcher unchanged; classification table
still total — `TemplateReload` moves between two intentionally-unmatchable buckets, and the
deferred bucket disappears, which canon does not require to exist). Every canon scenario stays
true with no delta, so no ADD/MODIFY is warranted.

## Alternatives considered

- **Register (Option 1)** — rejected: requires a per-exchange raise path that the probe shows no
  built-in path provides; registering a kind no built-in pipeline can raise would be dead vocabulary
  and would contradict the producer's documented ProcessorError mapping.
- **Keep DEFERRED_VARIANTS with updated rationale** — rejected: an always-empty classification set
  is dead structure; the guard and pins get simpler when it is deleted.
- **Rewrite the exclusion into a spec delta** — rejected: `dsl/spec.md` already pins the required
  behavior (inventory coverage + TemplateReload rejection); a delta would restate canon or change
  normative surface this change does not touch.
