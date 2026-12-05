# Proposal: idempotent-namespace

## Why

Two routes using the same key over one shared `IdempotentRepository` collide: the
second route sees the first route's key as an already-processed duplicate and
silently skips its child. Demo-team field request (bd `rc-xmqo2`). Keys are used
raw for `contains`/`add`/`remove` and for the process-local
`pending`/`in_flight` sets
(`crates/camel-processor/src/idempotent_consumer.rs`), so routes sharing a
repository have no way to partition key spaces.

Design is fixed by the e_opus ruling
(`inbox/reference/e-opus-idempotent-namespace-2026-12-05.md`): prefix the key,
do not build a logical partition (that would touch every backend).

## What Changes

- **camel-processor**: `IdempotentConsumerSegment` gains `namespace:
  Option<String>`. After the `on_missing_key` / empty-key decision and before
  any repository call, the key is composed once as `format!("{ns}:{key}")` when
  a namespace is set. Every repository operation AND the process-local
  `pending`/`in_flight` sets use the composed value. Absent namespace ⇒ key
  unchanged. The constructor re-validates the namespace as a fail-closed
  backstop (shared validator, one implementation).
- **camel-dsl**: `namespace: Option<String>` on `IdempotentConsumerStepDef` and
  `IdempotentConsumerBody` (route_ast). Validated at compile time against
  `^[A-Za-z0-9._-]{1,64}$` (rejects empty, whitespace, `:`, >64 chars). Never
  trimmed or rewritten. Fixed string, never an expression.
- **camel-core**: `BuilderStep::IdempotentConsumer` carries the field through to
  the segment constructor.
- **schemas**: regenerate via `cargo xtask schema` (never hand-edit); the field
  must appear in the JSON Schema `$defs.IdempotentConsumerBody` (including the
  generated copy embedded by camel-lint at
  `crates/camel-lint/schema/route-schema.json`) and in
  `schemas/ts/IdempotentConsumerBody.ts` (the `IdempotentConsumerStep` wrapper
  type is unchanged).
- **Docs**: mdBook pages that document the step
  (`docs/src/eip/idempotent-consumer.md`,
  `docs/src/yaml-dsl/step-verbs/resilience.md`) and
  `crates/camel-processor/CONTEXT.md` gain the `namespace` field, its
  validation rule, and the documented limitation.
- **CONTEXT-MAP.md**: new Key Terms entry recording the composed-key contract
  and the documented limitation: un-namespaced key `a:x` equals key `x` under
  namespace `a` (documented, not detected).

Excluded (ruling prohibitions): no `IdempotentRepository` trait or backend
change, no metric label, no expression namespace, no key change when absent.

## Acceptance criteria

- Two steps with namespaces `a` and `b` sharing one repository and the same
  message key both run their children; the repo ends with `a:k` and `b:k`.
- The failed-rollback recovery `remove` receives the composed key.
- A route without `namespace` stores the plain key (existing repository
  contents, e.g. Redis keys, stay valid).
- `""`, `" "`, `"a:b"`, 65 chars, `"a/b"` are all rejected by route compile
  with an error naming the field.
- Empty key + namespace still obeys `on_missing_key` and stores nothing.
- `cargo xtask schema --check` exits 0; the generated `IdempotentConsumerBody`
  TS type and JSON Schema declare `namespace`.

## Risk budget

Low: additive field, no trait/backend change, no stored-key change when absent.
Main risk is a missed composed-key call site (recovery or sets using the plain
key) — the prescribed tests cover the recovery path explicitly.

Affected crates: camel-processor, camel-dsl, camel-core. Bd: `rc-xmqo2`.
