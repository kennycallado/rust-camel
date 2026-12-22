# Design: js-lazy-entry-conversion

> Frozen contract per **e_opus ruling 808** (2026-12-22,
> `.opencode/fleet/inbox/reference/ruling-eopus-808-2026-12-22.md`), which
> adjudicated the round-3 spec-gate REJECT of the prior all-lazy design.
> F1–F6 and the documented limitations below are OUT OF CONTEST for the
> fresh spec-gate window; the blocking review scope is listed at the end.

## Approach

The install loop (`bindings.rs build_map_object`) eagerly converts every
entry and fails the whole install on one unrepresentable entry (bd rc-97et2:
an untouched beyond-safe-integer header refuses every mutating step). The
narrowed contract makes only the refusing entries lazy; everything else is
today's code path, untouched.

**F1 — Pending entries only.** Install keeps the eager `value_to_js` attempt
for every entry. Only entries whose conversion refuses with the conversion
class become *pending*. Any other error still fails install as today.
Representable entries install as data properties exactly as today.

**F2 — Pending accessor.** A pending entry is a configurable, enumerable
accessor on the null-proto `__data` backing object:

- the host getter ALWAYS throws the identity-marked refusal object — it
  never materializes a value;
- the host setter redefines `__data[k]` as a writable, enumerable,
  configurable data property holding the assigned value, redefining through
  the `__data` object captured by the host closure — never through the
  receiver — so `this`-spoofing cannot redirect the write;
- ordinary `[[Set]]` with `throw=false` invokes the setter, so facade
  `set`, the `camel.set_header`/`camel.set_property` aliases, and direct
  backing assignment (`camel.headers.__data.big = 7`) all complete the
  write through one mechanism (probe fact P1/P2).

**F3 — Snapshot.** `extract_maps_snapshot` stays. It skips pending keys and
records the raw JSON for each. Representable keys keep the converted
pre-run snapshot — today's same-conversion-both-sides symmetry, unchanged.

**F4 — Extraction.** Per pending key, the post-run walk classifies against
the live own-property descriptor of `__data[k]`:

- still our accessor (identity check: descriptor getter is strict-equal to
  the installed host getter handle, probe fact P5) → untouched → pass the
  raw JSON through, not written back (snapshot raw vs passthrough raw →
  equal);
- property absent → removal (snapshot raw present, post absent);
- data property or script-authored accessor → extract via the existing
  `js_to_value` path — a host-setter write or a script delete-then-reassign
  therefore commits its value against the raw snapshot.

Non-pending keys are unchanged. Validate-before-commit and rollback (body
included) are unchanged.

**F5 — Classification.** The identity-marked refusal, whether it escapes
during script evaluation (direct read, reader alias, whole-map enumeration
of `__data`) or during post-run extraction (a script-authored accessor
reading a pending key, probe fact P6), classifies as `JsLanguageError::
TypeConversion` with an operand-free public message → the `conversion`
class, per the existing handled-errors contract when caught.

**F6 — Unchanged.** Error classes, read-surface signatures
(`camel.headers.get/set/has/remove/keys`, `camel.header/property/
has_header/has_property`, `camel.set_header/set_property`), the facade +
`__data` shape, the body path (stream sentinel lazy, non-stream eager), and
read-only mode (`readonly_proxy` over `__data`; a pending get through the
proxy invokes the host getter and refuses, probe fact P4).

**Documented limitations** (spec-delta prose; advisory, never blocking):

- Laziness is per top-level entry: a map header holding one oversized
  integer inside is pending as a whole entry.
- Representable entries still convert eagerly — no per-entry performance
  laziness is promised.
- `Object.getOwnPropertyDescriptor` shows an accessor for pending keys
  where today it shows a data property.
- Whole-map enumeration (spread, `JSON.stringify` of `__data`) refuses if
  any entry is pending.
- No round-trip-faithful raw baseline exists and none is needed: raw JSON
  is compared only against raw passthrough (identical) or against a
  deliberately written value.

**Verification before the gate.** `tests/pending_entry_probe_facts.rs`
(executable, kept, later promoted into the proof suite) pins the boa facts
P1–P6 the contract rests on; a disagreement with F2/F5 parks the mission as
`blocked: probe-contradicts-ruling-808` before the gate opens.

## Affected crates

- `camel-language-js` (only crate): `bindings.rs` (pending-accessor install
  with host getter/setter, eager loop kept with a refusal branch),
  `value.rs` (operand-free refusal message variant), `engines/worker.rs`
  (snapshot skip of pending keys, extraction classification, marker
  classification in evaluation and extraction paths), `error.rs` (refusal
  marker plumbing), `expression.rs` (plumb pending-key handles; the
  existing refusal test keeps passing — its script reads `big`), new
  `pending.rs` module (pending-key registry + host accessor factories).
  CONTEXT.md gains a pending-entries paragraph.

## Architecture boundaries

Languages layer only, inside the crate-internal evaluation worker; no
camel-core, DSL, component, or service change; the data/control-plane split
holds. Pending state lives in the fresh per-eval bindings and run_eval
locals — nothing crosses evals or realm generations (js-engine-cache
isolation contract).

## Alternatives considered

- **All-lazy per-entry conversion (design v1–v3, rejected).** Every entry
  installed as a native getter converting on first access, the pre-run
  snapshot walk deleted, and the changed-only diff run against a raw-JSON
  baseline normalized by a pure `normalize_for_compare`. Rejected at the
  round-3 gate and by the ruling: the raw baseline must re-implement
  inbound JS object semantics (non-own keys like `__proto__` dropped by
  ordinary assignment, duplicate-key last-wins, numeric normalization) —
  the baseline surface has no end. Two of three gate criticals came from
  that baseline. The narrowed contract keeps the converted snapshot for
  representable entries and compares raw JSON only against raw passthrough
  for pending keys.
- **Raw-JSON strings parsed with JS `JSON.parse` on access:** rejected —
  silently rounds beyond-safe-range integers (lossy, owner decision
  2026-10-02).
- **Proxy get-trap per map:** rejected — composes badly with the existing
  read-only Proxy; plain accessors are descriptor-level.
- **Pre-filtering unrepresentable entries to `null`:** rejected — silently
  changes readable data; breaks native-or-refuse.
- **Rust-side `lazy`/`removed` bookkeeping updated by facade methods
  (round-2 design):** rejected — `set` over a pending getter left the key
  marked lazy and extraction passed the original through, losing the
  write; direct backing mutation could stale the markers too.
- **Non-configurable accessors to make backing mutation impossible:**
  rejected — observable descriptor-semantics change for scripts for a
  problem the host-setter mechanism already solves.
- **Full rhai-style AST binding plan:** rejected — JS needs no
  scope-rebinding analysis; the pending-accessor contract achieves the
  observable behavior without a script analyzer.

## Rejected review directions

Advisory findings from the fresh gate that attack the frozen contract
F1–F6 or the documented limitations are recorded here verbatim-summary and
NOT applied (ruling verdict-handling rule). None yet.

## Blocking review scope (fresh gate brief)

Passthrough, write, remove, remove-then-reinsert for pending keys;
validate-before-commit rollback; refusal classification in evaluation and
extraction; no regression for representable entries. Everything else in
this design is out of contest.
