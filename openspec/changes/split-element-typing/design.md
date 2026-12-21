# Design: split-element-typing

bd: **rc-xj1b1**. Mission 783. Probe + audit executed in design (worktree
`1934e0850`, 2026-12-21). No DB/driver/broker semantics are involved (pure
in-process body typing), so no external-system probe log is required.

## 1. Site audit — every production site implementing element-driven typing

The contract under audit: given a JSON array element, `Value::String(s)` →
`Body::Text(s)` (raw, unquoted), any other JSON element → `Body::Json(other)`.

| # | Site | file:line | Contract |
|---|------|-----------|----------|
| 1 | `derive_fragments`, `Value::Array` branch | `crates/camel-api/src/splitter.rs:84-87` | Identical. Declarative language split arrays: `let mut fragment = exchange.clone(); fragment.input.body = match v { Value::String(s) => Body::Text(s), other => Body::Json(other) };` |
| 2 | `split_body_json_array` | `crates/camel-api/src/splitter.rs:609-612` | Identical. Programmatic splitter: `arr.iter().map(|val| match val { serde_json::Value::String(s) => fragment_exchange(exchange, Body::Text(s.clone())), other => fragment_exchange(exchange, Body::Json(other.clone())) })` |

`camel_api::Value` is a re-export of `serde_json::Value`
(`crates/camel-api/src/value.rs`), so both matches are the same contract on
the same type.

**camel-core copy — verified moved.** bd rc-xj1b1 cites
`camel-core/src/lifecycle/adapters/step_compilers/splitting.rs:152-154`
(DeclarativeSplit `Value::Array` branch). Audited at `1934e0850`: that match
no longer exists in `splitting.rs` — the fragment derivation moved into
camel-api `derive_fragments` (site 1) in an earlier refactor; `SplitSource::Async`
calls `derive_fragments` (`splitter.rs:58`), and camel-core's
`BuilderStep::DeclarativeSplit` compiler (`splitting.rs:212`) reaches it
through the compiled `SplitterConfig`. No copy remains in camel-core.

**Third copy — out of scope, documented.** `camel-processor/src/stream_codec/ndjson.rs:44-47`
(`flush_batch!` single-record arm) runs the same two-arm match
(`Value::String(s) => Body::Text(s), other => Body::Json(other)`). This is the
NDJSON stream-codec record typing, aligned with the family rule by the
archived change `2026-12-20-ndjson-string-record-typing`. It IS literally the
same contract and swapping it to the helper would be behavior-neutral, but the
mission constraint restricts code changes to camel-api plus the parity-test
crate ("any other crate change = stop and report"), so it stays **unchanged**
here. Filed as bd follow-up rc-xj1b1 → new task for the human to approve
adopting the helper at that site in a separate change.

No other production site implements the two-arm element rule (grep over
`crates/**/src/**` for `Value::String(...) => Body::Text` shapes: only the
three sites above; all other `Body::Text` constructions are line-splits,
protocol decoders, or test fixtures with different contracts).

## 2. Normative requirement (canon quote)

`openspec/specs/eip-splitter/spec.md:86-92`, "Requirement: Fragment body
typing is element-driven":

> A split that derives fragments from JSON array elements SHALL type each
> fragment body from the array element it derives from: string elements
> produce `Body::Text`; number, boolean, object, nested-array, and null
> elements produce `Body::Json`. Fragment typing SHALL NOT depend on how many
> nodes the split expression matched. The rule holds for the declarative
> split and for the programmatic `split_body_json_array` expression alike.

Its scenarios cover N-match string nodesets, match-count parity, collect_all
indifference, and jsonpath string-array splits. **No other canon sentence**
mentions `body_json_array` fragment typing (grep of `openspec/specs/**`:
only this requirement; the `2026-09-25-splitjson` delta that introduced the
programmatic rule is archived, not canon).

## 3. Canonical helper

```rust
/// Element-driven fragment body typing for JSON array elements
/// (eip-splitter, "Fragment body typing is element-driven").
fn element_body(value: Value) -> Body
```

Placed beside `fragment_exchange` (`splitter.rs:540`), **private** (both
callers live in `splitter.rs`; the only identified cross-crate consumer —
`camel-processor` `ndjson.rs:44-47` — is explicitly deferred to follow-up
bd **rc-nn982**, which owns any export decision), `#[must_use]`
(ADR-0091: pure function whose ignored return is always a bug), doc comment
citing the canon requirement.

**Why `element_body(value: Value) -> Body` over
`element_fragment(exchange, value) -> Exchange`:**
- Site 1 (`derive_fragments`) does not need a new `Exchange` — it assigns
  `fragment.input.body` on an already-cloned fragment exchange. An
  exchange-returning helper would force site 1 to either discard headers/
  properties wiring it must not change, or keep its own body assignment
  (defeating single-source).
- Site 2 composes: `fragment_exchange(exchange, element_body(val.clone()))` —
  keeps `fragment_exchange` as the only exchange constructor.
- `Body`-returning is the smallest signature that both sites can consume
  without behavior or signature changes; no renames, no existing signature
  changes.

Both production call sites call `element_body`; the two hand-maintained
matches are deleted.

## 4. Parity-test seam (YAML `body_json_array`, above the camel-api unit seam)

**Seam: new file `crates/camel-dsl/tests/body_json_array_parity.rs`.**

Chain under test (all existing production code, exercised in order):
1. YAML `split: { expression: body_json_array, steps: [...] }` parsed by
   `parse_yaml` (`camel-dsl/src/yaml.rs:340`) → `yaml.rs:1579` arm maps the
   expression to `SplitExpressionDef::BodyJsonArray`.
2. Declarative compile: `compile_split_step`
   (`camel-dsl/src/compile.rs:2516`; `BodyJsonArray` arm at `:2551`) builds
   `BuilderStep::Split { config: SplitterConfig::new(split_body_json_array()), .. }`.
3. The test extracts the compiled `config.expression`
   (`SplitterConfig.expression` is `pub`; `SplitSource::Sync`) and executes it
   on an exchange whose body is `Body::Json(json!(["raw-a", 42]))`.
4. Assert: fragment 0 body is `Body::Text("raw-a")` (raw string, no JSON
   quotes — asserted via `matches!` on the variant AND string equality, so a
   `Body::Json(Value::String)` twin fails the match), fragment 1 body is
   `Body::Json(Number(42))`.

**Path topology (two independent consumers, one constructor):** the
declarative compile path (`compile_split_step`) and the canonical-command
path (`camel-core/.../commands.rs:1213`,
`CanonicalSplitExpressionSpec::BodyJsonArray`) do NOT feed into one another;
both independently call `SplitterConfig::new(split_body_json_array())`. The
parity test exercises ONLY the declarative path above. The canonical-command
arm is covered by the consolidation itself: after the refactor the splitter's
element rule is single-source inside `split_body_json_array`, so both paths
inherit it by construction.

**Why this is "above the camel-api unit seam":** the test never calls
`split_body_json_array()` directly. The expression under test is the one the
YAML parse + declarative compile path wired into the `BuilderStep::Split`
config, so a wiring regression (e.g. the YAML surface silently mapping
`body_json_array` to the wrong splitter) or a typing regression both fail it.
The camel-core `commands.rs:1213` arm is the runtime mirror of the same
`split_body_json_array()` constructor; consolidating the typing in camel-api
makes both paths single-source by construction.

Alternatives rejected:
- `camel-dsl/src/compile.rs` unit tests (`compile_step_split_body_json_array`
  at `:7172`): compile-only, never executes fragments — does not satisfy
  "runs the split".
- `camel-core` `commands_tests.rs`: reaches the canonical-spec conversion but
  cannot parse YAML (no camel-dsl dependency in camel-core) and its existing
  split tests target transaction rejections, not fragment typing.
- `camel-core` `splitting.rs` segment tests: drive the declarative **language**
  path, not the YAML `body_json_array` surface.

## 5. Negative-control evidence (mission requirement)

With the helper's string arm temporarily inverted
(`Value::String(s) => Body::Json(Value::String(s))`), run the new parity test:
expected FAIL (`Body::Text` assertions trip). Record the failure output in the
park report, then revert (the flip is never committed). The helper unit test
(string vs number/object/null arms) fails the same way.

## 6. Tests inventory

Existing (must stay green): `split_body_json_array_string_elements_become_text`
(`splitter.rs:697`), number/bool/object/null fragment tests
(`splitter.rs:720-735`), `fragment_exchange_splits_parent_claim`
(`splitter.rs:670`), camel-dsl compile tests (`compile.rs:7172+`,
`7489+`, `7608+`), camel-core splitting.rs declarative tests, and
camel-processor `test_splitter_json_array_body` (untouched).

New:
- Unit: `element_body_types_string_elements_as_text_and_other_elements_as_json`
  — string arm (`Body::Text("raw")`) vs number/object/null arms
  (`Body::Json`), exact variant + payload assertions.
- Parity: `yaml_body_json_array_string_elements_arrive_as_raw_text_fragments`
  (seam above); plus a non-string contrast element in the same test.

## 7. Spec decision

`skip_specs: true` (recorded in `.openspec.yaml` with the reason). The canon
requirement already normatively covers both sites and is implementation-agnostic
("The rule holds for the declarative split and for the programmatic
`split_body_json_array` expression alike"). A behavior-neutral single-source
refactor adds no behavior to specify; a delta would be tautological. No file
under `openspec/specs/**` is edited.

## 8. Docs

`docs/src/eip/splitter.md:33` describes the element-driven behavior and cites
the public `split_body_json_array()` splitter by name — both unchanged by this
refactor. No doc or CONTEXT file cites the hand-maintained match sites
(verified by grep). **No doc changes.**

## 9. Gates

`cargo test -p camel-api` · `cargo test -p camel-core --lib --features
test-support` · `cargo test -p camel-core --test
hexagonal_architecture_boundaries_test` · `cargo test -p camel-dsl` ·
`cargo test -p camel-processor` (split_segment coverage; production code
untouched, run anyway per mission order) · `cargo build --workspace` ·
`cargo test --workspace --lib` · `cargo clippy -p camel-api -p camel-core -p
camel-dsl -p camel-processor --all-targets -- -D warnings` ·
`cargo fmt --check --all` · `bash scripts/gates-local.sh` (transient
`systemd-run --user` unit, polled in-turn) · `openspec validate
split-element-typing --type change --json`.

Environment: `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target`,
`TMPDIR=/home/shared/tmp`, `/home/shared` free space checked before the sweep
(77 G at dispatch; abort/park below 15 G).
