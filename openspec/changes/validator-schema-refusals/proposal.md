# Proposal: validator-schema-refusals

## Why

The XSD schema-set discovery layer in `camel-component-validator`
(`schema_set.rs`) mirrors the Java xml-bridge's virtual-path / DOCTYPE policy,
but two refusals are fail-closed **late**: inputs the Java bridge refuses are
accepted by Rust discovery at endpoint creation and only fail at the first
`validate()` call (mission 361 Phase-3 review finding, bd `rc-067kq`).

Probed bridge reference (`SchemaSetCompiler.java`) — the refusal scopes are
**not identical today, and the Rust fix intentionally widens them**:

1. Java refuses raw `?`/`#` only in **relative references** at the
   LSResourceResolver ("reference contains a refused separator",
   `SchemaSetCompiler.java:542`) and `\` anywhere via `normalizeVirtual`
   (`rejectBackslash`, :373). In root names (:161), alias values (:135), and
   **decoded** relative references (:550, "percent-escaped delimiters are
   filename data"), Java treats `?`/`#` as filename data. Rust
   `normalize_virtual` accepts `\`, `?`, `#` as ordinary segment characters in
   ALL positions, so a fixture file named `weird?.xsd` passes endpoint
   creation and is refused by the bridge only at first validate. The Rust fix
   refuses all three characters in every `normalize_virtual` position —
   root basename (literal), alias values and resolved import/include targets
   (after one percent-decode) — a deliberate fail-closed superset of the
   bridge policy: refusal happens earlier (endpoint creation) and is
   position-uniform. Exact-match absolute alias URI **keys** are unaffected
   (they are validated as URIs and never pass through `normalize_virtual`;
   only alias *values* do).
2. `preparseForDoctype` parses every transmitted resource with a hardened
   reader and refuses any DOCTYPE-bearing resource
   (`SCHEMA_SET_RESOURCE_INVALID`). Rust `parse_schema_refs` silently ignores
   `quick_xml::events::Event::DocType`, so a DOCTYPE-bearing XSD passes
   endpoint creation and is refused only at first validate.

## What Changes

- `normalize_virtual` refuses `\`, `?`, `#` (anywhere in the input it
  receives: the literal root basename, or an alias value / resolved target
  after one percent-decode) with an endpoint-class `ValidatorError::endpoint`
  before segment processing; the refusal table grows backslash / `?` / `#`
  rows (root, nested-importer, and alias-value positions) plus
  decoded-delimiter rows. Two existing tests that assert encoded-delimiter
  filenames are **discovered** (`child%23v1.xsd` → `child#v1.xsd`,
  `child%3Fv1.xsd` → `child?v1.xsd`) are reversed to expect refusal: the
  refusal is intentionally wider than the bridge's post-decode acceptance.
- `parse_schema_refs` gains an `Event::DocType(_)` arm returning an
  endpoint-class error (fail closed) instead of ignoring; a DOCTYPE-bearing
  XSD resource is refused at discovery.
- Both refusals already sit on the endpoint-creation call path
  (`CompiledValidator::compile_xsd` → `discover_schema_set` /
  `discover_embedded_schema_set`), before any bridge call — no call-path
  change is needed.
- Spec delta: one new requirement in `validator-component` canon covering the
  discovery refusal policy (canon was silent).
- Single crate: `camel-component-validator` (+ openspec change dir). Docs
  untouched (CONTEXT/README do not enumerate refusal rules).

## Acceptance criteria

- Every input the bridge refuses on the reference path is refused by Rust at
  endpoint creation; Rust additionally refuses decoded `?`/`#` virtual paths
  the bridge would accept post-decode (intentional fail-closed superset,
  recorded above). No refusal is deferred to the first validate.
- Unit table rows cover backslash / `?` / `#` filenames (root and
  nested-importer positions), alias-value separators, decoded delimiters,
  and a DOCTYPE resource is refused. The two encoded-filename discovery
  tests are reversed to expect refusal.
- Existing unit suite stays green; before/after counts recorded
  (baseline: 202 lib tests pass).
- `openspec validate validator-schema-refusals --type change --json` passes.

## Risk budget

- Rust refuses `\`/`?`/`#` in every `normalize_virtual` position, including
  **after** the single percent-decode; the bridge re-checks only `\` after
  decoding and accepts decoded `?`/`#` as filename data (root names, alias
  values, decoded relative references). A file referenced as `child%23v1.xsd`
  now fails at endpoint creation instead of resolving a key the bridge would
  accept — two existing discovery tests are reversed accordingly. Fail-closed
  direction, earlier and position-uniform; acceptable per mission contract.
- No behavior change for separator-free, DOCTYPE-free schema sets.

Bd: rc-067kq
