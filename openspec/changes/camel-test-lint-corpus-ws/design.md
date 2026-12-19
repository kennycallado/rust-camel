# Design: camel-test-lint-corpus-ws

## Approach

Add one corpus fixture exercising a plain `ws://` URI through the production lint
catalog, plus one explicit assertion in `lint_corpus.rs` locking the zero-diagnostic
outcome. The fixture is already written and probed (see Audit §3).

## Audit (deliverable 1)

### 1. How the corpus harness works (`crates/camel-cli/tests/lint_corpus.rs`)

- **Discovery** — `discover_corpus()` (:84-124) globs
  `examples/**/*.{yaml,yml,json}` and `crates/**/tests/fixtures/**/*.{yaml,yml,json}`
  over the workspace root, dedupes into a `BTreeSet`, and filters out:
  `examples/validator/schemas/` (payload schemas, not routes), reserved documents
  (`*.test.yaml` / `*.job.yaml` via `camel_dsl::discovery::is_reserved_document` — the
  same predicate `camel lint` applies), and any path with a `target/` component
  (wasm guest build artifacts, rc-l4tc). Paths are reported relative to the workspace
  root; that relative string is the baseline key.
- **Emitted map** — `run_corpus()` (:127-156) builds the production engine
  (`production_engine()`, which calls `register_builtin_components_for_lint` — ws is
  registered through the camel-ws component metadata), lints every file, and collects
  `rel_path -> set<(code-display, severity-display)>`. Under a `tests/fixtures/` path
  pair the CLI's Stage C exemption suppresses `R-MOCK` (component fixtures legitimately
  target `mock:`); irrelevant here, the fixture uses `log`.
- **Baseline equality** — `load_baseline()` parses
  `tests/fixtures/lint-corpus-baseline.ron` (a RON list of
  `(relative_path, [(code, severity), …])` tuples with `//` justifications) into the
  same map shape. `compare()` (:178-208) fails on either direction: `emitted \ baseline`
  = `FALSE-POSITIVE` (a new diagnostic names file + code), `baseline \ emitted` =
  `MISSING-REGRESSION`. The gate test is `corpus_zero_false_positives`.

### 2. Does a plain ws route emit diagnostics? — probe result: zero

Design-time probe (this worktree, production engine, default `flavor-regular` features):
with `ws-plain-uri.yaml` (route `from: "ws://localhost:8080/path"`, one `log` step)
present in the corpus, `cargo test -p camel-cli --test lint_corpus
corpus_zero_false_positives` **passes** — the fixture contributes no emitted diagnostic
and needs **no baseline entry**. Post-rc-zjdqk the camel-ws `config` macro declares
`subprotocols_str: String` with `#[uri_param(name = "subprotocols", default = "",
…)]` (`crates/components/camel-ws/src/config.rs:120-125`), so the inferred metadata is
optional and the required-option walk in `ruriknown.rs:365-378` (`canon.required &&
!option_present(...)`) never fires for it.

### 3. Pre-change failure mode (before rc-zjdqk / mission 738)

Without `default = ""`, the macro inferred `subprotocols` as **required** metadata, so
`R-URI-known:missing-required-option` (Severity::Error) fired on every plain `ws://`
URI (`ruriknown.rs:365-378`). With this fixture in the corpus, that regression now
fails the suite twice: the gate reports `FALSE-POSITIVE:
crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml emits
R-URI-known:missing-required-option(error) not in baseline`, and the explicit
assertion below fails with a targeted message.

### 4. Legitimately expected diagnostics

None. Zero-diagnostic fixtures are the norm in this corpus (e.g. the clean side of
`mcp-name-charset.yaml`'s sibling pair) and carry no baseline tuple.

## Implementation

1. **Fixture** (written, probed): `crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml`
   — header comment citing rc-32bti / rc-zjdqk, `routes:` list with id
   `ws-plain-uri`, plain endpoint, `log: "ready"` step, matching the
   `env-int-placeholder.yaml` house style (English, concise).
2. **Lock**: new `#[tokio::test]` `ws_plain_uri_emits_no_diagnostics` in
   `lint_corpus.rs`: read the fixture through the production engine (same engine +
   Stage C exemption logic as `run_corpus`), assert the emitted set is **empty**. On
   regression the assert message names the observed diagnostics, so the failure points
   at the metadata revert directly. The generic set-equality gate remains the
   second net.
3. **No baseline edit**: zero diagnostics ⇒ no tuple; adding one would be a lie the
   `MISSING-REGRESSION` direction would reject.

## Affected crates

- `camel-cli`: tests only — `tests/lint_corpus.rs` (+1 test), `tests/fixtures/lint-corpus/ws-plain-uri.yaml` (new).

## Architecture boundaries

No boundary is crossed: the change only reads the production catalog from an
integration test. Runtime / DSL / Components / Services / Languages / Functions are
untouched. Relevant canon: component metadata is the single source the lint rule
consumes (metadata-vs-lint agreement is the rc-zjdqk lesson); ADR-0055 leaf-sink
test placement is respected (the test lives beside the corpus gate it extends, in
`camel-cli`, whose lane already runs it).

## Alternatives considered

- **Baseline the expected diagnostic instead of asserting zero** — rejected: the
  mission directs zero-diagnostics expectation; baselining would cement the diagnostic
  and mask a future metadata revert as "expected".
- **Only rely on the generic set-equality gate** — rejected (mission deliverable 3):
  the generic failure names a baseline mismatch, not the cause; the explicit
  assertion gives a targeted regression message and survives baseline reshuffles.
- **Put the fixture under `examples/`** — rejected: `examples/` is user-facing
  documentation territory; the corpus fixtures directory is the established home for
  gate witnesses (`env-int-placeholder.yaml` precedent).

## Risk

Test-only; worst case is a fixture emitting an unexpected diagnostic — the probe
already closed that. If a future flavor change alters ws metadata, the gate (not this
design) is the tripwire.
