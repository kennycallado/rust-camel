# Design: segment-anchor-oneof

## Approach

Replace the substring marker match in
`crates/camel-lint/src/rules/rschema/permission.rs`
(`collect_permission_oneof_paths`, `OneOfNotValid` arm) with a
segment-anchored match on the error's schema path: split `schema_path()`
on `/` KEEPING EMPTY TOKENS (raw `split('/')`, NO `.filter(|s| !s.is_empty())`)
and require the ADJACENT pair `RouteDslPermissionValueSource` then
`oneOf` to appear anywhere in the raw segment sequence. The
`PERMISSION_VALUE_SOURCE_ONEOF_MARKER` substring constant is removed;
the doc comment stays and is updated with the probe evidence below
(why segment-anchor, not substring).

Empty tokens are load-bearing (bless round 1, important finding): a JSON
Pointer may legally contain an empty token
(`/$defs/RouteDslPermissionValueSource//oneOf` — an empty-name token
between the def and `oneOf`). The old substring check REJECTS that path
(`...Source//oneOf` does not contain the contiguous substring
`...Source/oneOf`); a filter-dropping design would ACCEPT it, weakening
the anchor. Raw adjacency preserves the old exactness while killing the
suffix-named false-match class. Pinned by unit test 5 below.

Implementation shape mirrors the file's existing
`permission_value_source_field` loop (no allocation, prev-segment walk —
but over the RAW split, unlike the field helper which filters empties
for its own tail-match semantics):

```rust
fn is_permission_value_source_oneof(schema_path: &str) -> bool {
    let mut prev = "";
    for segment in schema_path.split('/') {
        if prev == "RouteDslPermissionValueSource" && segment == "oneOf" {
            return true;
        }
        prev = segment;
    }
    false
}
```

The double guards (instance-path tail `resource`/`action`, def's single
ref-site) stay byte-identical; the diagnostic text stays byte-identical.

## Probe evidence (all run against the workspace's actual jsonschema 0.60.2)

### jsonschema 0.60.2 API facts

- `ValidationError::schema_path()` returns `&Location`
  (`jsonschema::paths::Location`, a `Arc<str>` JSON-pointer wrapper).
  Public accessors: `as_str()`, `as_bytes()`, `is_empty()`, `join()`,
  `iter()`, `segments()` (source: registry crate source `src/paths.rs`
  `pub struct Location(Arc<str>)` + `impl Location`, ~:631-751;
  `src/error.rs:457`).
- `Location::segments()` and `iter()` are UNSUITABLE for this match:
  `segments()` is implemented as
  `as_str().split('/').filter(|p| !p.is_empty())` — it DISCARDS empty
  pointer tokens (and unescapes `~0`/`~1`), so a synthetic
  `/$defs/RouteDslPermissionValueSource//oneOf` path would collapse into
  an adjacent match, reintroducing the exactness hole the raw substring
  check did not have. The predicate therefore splits `as_str()` on `/`
  RAW (keeping empty tokens) — this is the reason raw splitting is used,
  not accessor absence (bless round 1 corrected the earlier claim that
  no segment accessor existed).
- Version note: the existing `permission.rs` doc comment claims
  "probe-confirmed against jsonschema 0.52.1" — stale: the workspace
  pins `jsonschema = "0.60"` (Cargo.lock 0.60.2). The shape below was
  re-confirmed live on 0.60.2; the stale version reference is corrected
  in the same doc comment during implementation.
- Nested branch errors inside `OneOfNotValid`/`AnyOf` contexts remain
  owned `ValidationError<'static>` with `kind()`, `schema_path()`,
  `instance_path()` (source: `src/error.rs`; behavior unchanged from the
  0.52.1-era walker — the 15 existing pipeline tests pass on 0.60.2).

### schema-path shape (probe test, hand-written schema + real def names)

A def with a failing exactly-one `oneOf` under `$defs` produces a
top-level `OneOfNotValid` whose schema path is
`/$defs/<DefName>/oneOf`, with per-branch `Required` children at
`/$defs/<DefName>/oneOf/<N>/required`:

```
=== def=RouteDslPermissionValueSource
 kind=OneOfNotValid schema_path=/$defs/RouteDslPermissionValueSource/oneOf instance_path=/resource
   kind=Required schema_path=.../oneOf/0/required instance_path=/resource
substring-marker-matches=true
```

The probe also ran the REAL pipeline positive control: all 15 existing
permission value-source tests in
`crates/camel-lint/src/rules/rschema/tests.rs` pass unchanged on 0.60.2,
which proves the substring marker still matches
`/$defs/RouteDslPermissionValueSource/oneOf` end-to-end today.

### Confirmed false-match class (probe-confirmed, bd claim corrected)

| def name | schema path | substring matches today? | segment pair matches? |
|---|---|---|---|
| `RouteDslPermissionValueSource` | `/$defs/RouteDslPermissionValueSource/oneOf` | YES (intended) | YES (intended) |
| `LegacyRouteDslPermissionValueSource` | `/$defs/LegacyRouteDslPermissionValueSource/oneOf` | **YES — FALSE MATCH** | no |
| `RouteDslPermissionValueSourceExtended` | `/$defs/RouteDslPermissionValueSourceExtended/oneOf` | no | no |

- bd rc-bu7gt claimed `RouteDslPermissionValueSourceExtended` would
  false-match. The probe DISPROVES that: `...SourceExtended/oneOf` does
  not contain the contiguous substring `RouteDslPermissionValueSource/oneOf`
  (the `Extended` suffix sits between `Source` and `/oneOf`). Report to
  the master: bd description needs correction, not the code's diagnosis.
- The REAL false-match class the substring admits: a def whose name ENDS
  WITH `RouteDslPermissionValueSource` (suffix-named, e.g.
  `LegacyRouteDslPermissionValueSource`, `McpRouteDslPermissionValueSource`).
  Its schema path embeds the marker contiguously, so a future such def
  with its own failing `oneOf` is misclassified as a permission
  value-source failure by `collect_permission_oneof_paths`. Segment
  anchoring kills exactly this class (adjacent pair
  `["LegacyRouteDslPermissionValueSource", "oneOf"]` ≠
  `["RouteDslPermissionValueSource", "oneOf"]`).
- The negative test therefore pins the SUFFIX-NAMED def
  (`LegacyRouteDslPermissionValueSource`) as THE false-match case — the
  mission pre-authorized this substitution ("if the probe shows another
  shape actually false-matches today, pin that one as the negative case —
  state which in the park").
- Residual, recorded honestly: segment anchoring does NOT reject a path
  where the exact adjacent pair appears BELOW a def boundary (e.g. a
  property named exactly `RouteDslPermissionValueSource` with a failing
  `oneOf`: `/$defs/Foo/properties/RouteDslPermissionValueSource/oneOf`
  still matches). That residual is out of bd scope, unreachable from the
  generated DSL schema today (no such property name exists), and remains
  guarded by the two existing double guards. No further hardening here.

## Test seam decision

Negative-control tests live in a `#[cfg(test)] mod tests` INSIDE
`crates/camel-lint/src/rules/rschema/permission.rs` (not in
`rschema/tests.rs`). Why:

- The unit under test is `collect_permission_oneof_paths` and the new
  predicate; the negative cases need validation errors from HAND-WRITTEN
  schemas carrying synthetic def names
  (`LegacyRouteDslPermissionValueSource`, `RouteDslPermissionValueSourceExtended`)
  that do not exist in the real generated DSL schema — the pipeline-level
  `analyze()` seam in tests.rs cannot fabricate those defs.
- The seam: `jsonschema::validator_for(&schema)` on a tiny hand-written
  schema mirroring the injected exactly-one `oneOf` shape (three
  `literal`/`header`/`property` branches, `required` + `additionalProperties: false`),
  `validator.iter_errors(&instance)` on `{"resource": {}}`, then walking
  the error tree with the real `collect_permission_oneof_paths`.
  Meaningful because it exercises the SAME match predicate the pipeline
  uses, on the SAME error-tree shape jsonschema 0.60.2 produces (probe
  confirmed), while isolating the synthetic-def negative from the
  real-schema pipeline tests.
- tests.rs keeps its role as the pipeline regression proof: the 15
  existing permission value-source tests run unchanged as the positive
  control through `analyze()` (real def, real schema). No new pipeline
  test is added — a synthetic def cannot reach the generated schema.

Test set (all executable, name/arrange/act/assert):

1. `permission_oneof_real_def_matches` — positive: real def name →
   collector pushes `/resource`.
2. `permission_oneof_suffix_named_def_does_not_match` — the fix: def
   `LegacyRouteDslPermissionValueSource` → collector pushes NOTHING
   (would have matched under the old substring).
3. `permission_oneof_extended_named_def_does_not_match` — def
   `RouteDslPermissionValueSourceExtended` → collector pushes NOTHING
   (passes before AND after; pins the corrected bd claim).
4. `permission_oneof_branch_required_noise_skipped` — the branch
   `Required` errors under `.../oneOf/N/required` never match (collector
   returns empty on a tree containing only branch noise).
5. `permission_oneof_empty_pointer_token_does_not_match` — exactness
   pin (bless round 1): a synthetic schema path
   `/$defs/RouteDslPermissionValueSource//oneOf` (empty pointer token
   between def and `oneOf`) does NOT match — the raw-split adjacency
   rejects it exactly like the old substring did. Reachable at the
   predicate seam (the predicate is a free function over the path
   string; a hand-written schema cannot emit empty def-name tokens, so
   this case is pinned directly on the predicate, not through the
   validator).

## Coverage claims (scoped precisely)

- The 15 existing permission value-source tests in tests.rs are PIPELINE
  REGRESSION CONTROLS (real def, real schema, real `analyze()` path) —
  they are not claimed to be a 1:1 map of the canon scenarios; e.g. the
  credential oneOf regression (tests.rs ~:3168) is a separate
  non-permission control, and canon's schema-sync scenario is enforced
  by `cargo xtask schema --check` (already a gate in
  AGENTS.md ## QUALITY GATES), not by these tests. Their role here: any
  targeted-diagnostic regression from the predicate rewrite fails loudly.
- The predicate-seam unit tests above prove the match contract itself
  (positive + suffix-named negative + Extended negative + branch-noise
  negative + empty-token negative).

## Affected crates

- camel-lint: `src/rules/rschema/permission.rs` only — predicate rewrite
  + `#[cfg(test)]` unit tests.

## Architecture boundaries

No port, adapter, or cross-crate surface changes. camel-lint's R-SCHEMA
rule keeps its byte-identical diagnostic contract; only the internal
match predicate is reshaped. No schema regeneration (`route-schema.json`
untouched), no runtime behavior change.

## Spec disposition

`skip_specs: true`. Canon `openspec/specs/route-lint/spec.md` (the
targeted permission value-source requirement, ~:1055-1105) states the
behavior abstractly — field-named exactly-one diagnostics, canonical
found-set, "Non-permission `oneOf` failures SHALL keep their pre-change
diagnostic shape" — and names NO substring mechanism, no marker constant,
no internal matching strategy. This change is a pure internal-guard
hardening: acceptance semantics are unchanged and every existing canon
scenario keeps passing. No delta specs are authored; rationale recorded
here.

Coverage note (bless round 1): the claim that the 15 pipeline tests "map
1:1 onto the canon scenarios" was overstated and is withdrawn — they are
pipeline regression controls (the credential regression at tests.rs
~:3168 is a separate non-permission control; canon's schema-sync
scenario is enforced by `cargo xtask schema --check`, already a gate),
not a scenario-map proof. See ## Coverage claims above.

## Docs disposition

`grep -rn "RouteDslPermissionValueSource\|PERMISSION_VALUE_SOURCE_ONEOF_MARKER"`
over `openspec/specs/`, `docs/`, `CONTEXT-MAP.md`, `GLOSSARY.md` finds
only the abstract canon requirement (route-lint/spec.md) — no doc or
CONTEXT cites the marker or the substring mechanism. No docs changes.

## Phases (optional)

Single-phase, single-task-sized change (one file + tests). No phase
decomposition.
