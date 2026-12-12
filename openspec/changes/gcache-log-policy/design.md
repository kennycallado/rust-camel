# Design: gcache-log-policy

## Approach

Single edit pass over two files, then gates. No behaviour change: the Rust diff edits
only the three marker comments.

### Per-site classification (the deliverable — verdict before touch)

Taxonomy authority: ADR-0012 "Taxonomy (normative)". The sites:

| Site | Event | Outcome returned |
|------|-------|------------------|
| `cache_eip.rs:262` `fn write_back` | repository `set` rejects with `cache: max_entries` (capacity full) | `PipelineOutcome::Completed(exchange)` — uncached passthrough |
| `cache_eip.rs:269` `fn write_back` | serialized body exceeds `max_entry_bytes` | `PipelineOutcome::Completed(exchange)` — uncached passthrough |
| `cache_eip.rs:463` `CacheService::run_miss` | stream write-back `set` hits capacity full | `PipelineOutcome::Completed(exchange)` — uncached passthrough |

**Verdict: all three are category (a) — Pipeline Processor/Producer invocation,
handler-owned.** Argument:

1. **Site shape is (a)'s subject.** `CacheService` is an `OutcomePipeline` processor
   (cache EIP write-back / miss flow). Category (a) covers emitters inside a pipeline
   processor; the emitter here is that processor reporting its own policy decision.
2. **A skip is not a failure.** All three paths return `Completed(exchange)`: no error
   exchange is produced, nothing flows to CrashNotification/supervisor, and the route
   handler owns the (successful, uncached) outcome. ADR-0012's tie-breaker question —
   "does this error path produce an Exchange that flows into a route pipeline with an
   `ErrorHandlerLayer`?" — resolves to: no *error* exchange at all; the exchange flows
   onward as a normal Completed outcome. That is the inside-contract side of the
   boundary, i.e. (a).
3. **(g) is excluded by definition.** (g) is *endpoint/producer creation failure*
   (permanent) requiring `error!` + `HealthCheckRegistry::force_unhealthy_for_route`.
   None of that applies: no endpoint/producer is created at these sites, the route
   stays fully functional (uncached passthrough is the cache EIP's documented degrade
   path), and the routes are not pinned unhealthy.
4. **No (b′)/(e) machinery.** Not a consumer side-effect failure, not a server
   accept/retry loop; no `increment_errors` signal replacement is warranted — nothing
   failed.
5. **Level is already compliant.** The (a) row prescribes `debug!` or `warn!`; the
   sites log `debug!`. **No level change.** The `debug!` level is also right on the
   merits: per-message skips are high-frequency operational detail, not operator
   alerts.

**No ADR-0012 amendment is needed** — an existing category fits, so the mission-order
branch "propose the smallest amendment" is not taken. The `g:cache` marker family is
*retired* (renamed), not defined. No ADR is edited (mission order).

### Marker edits

```
:258/:262  hoist trailing `); // log-policy: g:cache:capacity-full-skip`
           to standalone `// log-policy: handler-owned` directly before `tracing::debug!(` (:258)
:269       `// log-policy: g:cache:oversized-skip`  →  `// log-policy: handler-owned` (already preceding :270)
:459/:463  hoist trailing `); // log-policy: g:cache:capacity-full-skip`
           to standalone `// log-policy: handler-owned` directly before `tracing::debug!(` (:459)
```

`handler-owned` is the ADR-0012 annotation grammar's name for category (a), placed on
the standalone line immediately preceding the log macro (ADR-0012, matching `:269` and
every other `handler-owned` site in `crates/`).

### Lint probe (run by the mission, conclusions recorded here)

- `lint-log-levels` validates marker syntax **only on `error!` lines**
  (`scripts/xtask/src/main.rs:4492` gates on `error_re`; `:4523` is inside that gate)
  and reads only the standalone preceding line via `parse_log_policy(prev)`
  (`:4084-4099`, `:4493-4494`). Hoisting `:262` and `:463` above `tracing::debug!(`
  arms the ADR's `handler-owned` guard if a future edit ever escalates `debug!` to
  `error!`. No new lint test needed.
- Marker count is unchanged (3 `// log-policy: handler-owned` markers in
  `cache_eip.rs`), so the CONTEXT census total of 28 `// log-policy:` hits stays exact.

### CONTEXT.md updates

Three table rows: Category `g:cache (debug skip — unclassified, follow-up bd)` →
`(a) handler-owned`; Annotation text keeps the same `<marker> — <description>` format
with the new marker text. The census prose paragraph (lines 265–273) rebalanced: "eleven
(a) handler-owned ... three g:cache debug-level skip sites carry an unclassified marker
family (follow-up bd)" becomes fourteen (a) handler-owned sites (eleven `warn!` + three
`debug!` skips), and the g:cache sentences closing that paragraph are replaced by the
classification statement (bd rc-f62hz verdict). Format and row order untouched — same
format, no re-census.

## Affected crates

- `camel-processor`: 3 comment-line marker edits in `src/cache_eip.rs`; 3 table rows +
  the census prose paragraph in `CONTEXT.md`. No API, behaviour, or manifest change.

## Architecture boundaries

No boundary is crossed: the change edits in-crate comments and crate-local docs. The
runtime, DSL, components, languages, and functions layers are untouched. The taxonomy
source of truth (ADR-0012) is read-only here by mission order.

## Phases (optional)

Omitted — single-phase change (one coherent slice, two files).
