# Design: language-property-naming

## Probe audit (facts, 2026-12-21, worktree @ 437b5380d)

- **MiniJinja** (`crates/languages/camel-language-minijinja/src/engine.rs`):
  context map `:441-444` exposes `body`, `headers`, `exchangeProperty`
  (both map entries wrap `Serde(&exchange.properties)` style serde views);
  callables `header`/`property`/`has_header`/`has_property` at `:445-448`.
  **No `properties` alias.** `MeasurementCtx` (`:549-553`) serializes the
  property map under `#[serde(rename = "exchangeProperty")]` only. Note the
  sizing pass (`engine.rs:399-412`) only SERIALIZES the context to enforce
  `max-context-size` — it never renders templates or checks undefined
  names, so the alias cannot break the sizing pass; without the alias
  entry the sizing pass would simply undercount what the render build
  carries. Adding the alias entry means BOTH names count toward
  `max-context-size` (boundary: empty body/headers, property `k="v"` →
  serialized context is exactly 76 bytes; limit 76 succeeds, limit 75
  fails with the context-size error). No existing test renders
  `exchangeProperty` (grep: only the two engine.rs hits).
- **JS** (`crates/languages/camel-language-js/src/bindings.rs`): readers
  `camel.header/property/has_header/has_property` all exist (`:158-239`);
  `camel.set_property(name, value)` mutator at `:241-262`: mutating mode
  captures the properties map object and `data_obj.set(...)` writes into the
  live backing data (write-back diffs it); read-only mode installs
  `throwing_mutator(sentinel, ctx)`. **No `camel.set_header` binding.**
  The read-only static scanner (`expression.rs:262`) ALREADY rejects
  `camel.set_header(...)` calls at create time (`set_header` Sym interned
  beside `set_property`) — bd's reader half was stale, the scanner
  anticipated the name.
- **Rhai** (`crates/languages/camel-language-rhai/src/lib.rs`): `body`,
  `headers`, `properties` variables + the four readers (`:915-933`,
  `:961-992`); mutation is map-assignment based; `set_header()`/`set_property()`
  deliberately unregistered (`:877`), rejected as callees in read-only
  (`READ_ONLY_MUTATION_FNS :456`). Surface matches `docs/src/languages/rhai.md`
  exactly. **No gap → no change.**
- **Canon**: `openspec/specs/language-value-boundary/spec.md` names the
  surface in "Read surface parity across evaluation modes" (`:1013`,
  MiniJinja `body`/`headers`/`exchangeProperty` entries; JS reader/mutator
  enumeration) and "Read-only expressions cannot mutate the Exchange"
  (`:804`, JS compile-time walk list). Both need MODIFIED deltas —
  `skip_specs` does not apply.

## Approach

Additive-only, mirroring existing code paths:

1. **MiniJinja alias**: in the context map (`engine.rs:441-444`) add a
   `"properties"` entry whose value is built exactly like the
   `exchangeProperty` entry (`Serde(&exchange.properties)`). Keep
   `exchangeProperty` untouched (back-compat). Add a matching
   `properties` field to `MeasurementCtx` (same map reference) so the
   `max-context-size` sizing pass stays faithful to what a render builds.
   Glossary framing: `properties` is a SECOND TEMPLATE NAME for the same
   Exchange property map — it does not change the Exchange data model
   (CONTEXT-MAP.md keeps language bindings separate from Exchange data,
   `:19`/`:149`). `camel-template` inherits the alias for free through the
   shared context builder (`src/producer.rs:126-138`) — no component code
   change. Update the module/
   function doc comments that enumerate the context entries and the README
   S3 bullet (`README.md:42`).
2. **JS mutator**: in `build_camel_global` (`bindings.rs`, after the
   `set_property` block) add a `set_header` binding with the identical
   shape: mutating mode captures the headers map object and writes via
   `map_data(headers, "headers", ctx).set(...)`; read-only mode installs
   `throwing_mutator(sentinel, ctx)` — the same sentinel `camel.set_property`
   throws. Write-back needs no changes: the closure writes into the same
   live headers backing object that `camel.headers` wraps, so the existing
   changed-entries write-back (`spec :767`) picks it up. Update the
   `build_camel_global` doc comment, README bindings table, and CONTEXT.md
   (its `:83` mutation list already names `camel.set_header` — becomes true).
3. **Tests**: MiniJinja — render `{{ properties.k }}` and
   `{{ exchangeProperty.k }}` against the same exchange and assert equal
   output; alias presence/strict-undefined behavior for a missing key;
   max-context-size boundary (empty body/headers, property `k="v"`:
   build succeeds at limit 76, fails with the context-size error at 75).
   JS — mutating `camel.set_header` writes back to the exchange
   (`camel.set_header("k", "v"); camel.headers.get("k")` returns `"v"` and
   the Exchange header is `"v"` after the step); read-only runtime refusal
   through an undecidable form (`const m = camel.set_header; m("k", "v")`)
   fails with the same typed read-only error and `script:` hint as
   `set_property`, header absent; create-time scanner rejection unchanged
   (direct `camel.set_header(...)` call in a read-only expression is
   rejected at create time — `expression.rs:84-88,2010-2063` already
   covers the aliased set_property case this mirrors).

## Affected crates

- `camel-language-minijinja`: context alias + measurement alias + docs.
- `camel-language-js`: `set_header` binding + docs.
- `camel-language-rhai`: none (audit-only).

## Architecture boundaries

Languages layer only. No DSL, Runtime, Components, or Services changes; no
new port or cross-crate type. The alias is a template-context concern; the
mutator is a host-binding concern; both stay inside their crates. Spec
deltas live in the existing `language-value-boundary` domain.

## Alternatives considered

- Rename `exchangeProperty` → `properties` everywhere: rejected — breaks
  every existing MiniJinja template and the spec canon; the order asks for
  an alias.
- Add `properties` alias to Simple/Rhai too: rejected — Simple's
  `exchangeProperty.<name>` accessor is DSL-namespace canon (`dsl/spec.md:1313`)
  and Rhai already exposes `properties`; no bd gap.
- Implement JS `set_header` as sugar over `camel.headers.set`: rejected —
  a first-class native function mirrors `set_property`'s capture/throw shape
  and keeps the read-only sentinel path identical.

Single phase; ~2 tasks (one per crate) plus docs/spec tasks folded in.
