# Proposal: container-header-overrides

## Why

`camel-component-container` (crate path `crates/components/camel-container/`) reads seven exchange headers (`CamelContainerAction`,
`CamelContainerImage`, `CamelContainerVolumes`, `CamelContainerCmd`,
`CamelContainerId`, `CamelContainerNetwork`, `CamelContainerName`) as
configuration input and lets them override endpoint configuration with no
opt-in. A route that takes untrusted exchange data (Kafka/JMS/RabbitMQ peer,
HTTP client, file) into a container producer lets that source select the image,
the host bind mounts, or the exec command. `parse_volume_str` accepts any host
bind, including `/:/host:rw`.

This violates ADR-0032 (exchange data is untrusted and must not cross into an
executable sink or resource decision). It is GitHub AI Scan alert #24 and bd
`rc-20kax` (P1; blocks rc.4 / 0.77.0).

## What Changes

- Add the endpoint parameter `allowHeaderOverrides` (boolean, default `false`).
  This is an off-by-default security opt-in enforcing ADR-0032, a primary
  capability surface like the sql `allowDynamicQuery` option (not an ADR-0090
  compatibility-register entry).
- With `allowHeaderOverrides=false`, any of the seven gated headers present on
  the exchange fails the producer with `ProcessorError` naming the header,
  before any Docker call. Endpoint configuration wins. The failure applies to
  every producer operation and to result headers written by an earlier
  producer in the same route.
- With `allowHeaderOverrides=true`, header overrides behave as before except
  header-sourced volumes: host binds are allowed only when the bind source is
  under the new endpoint parameter `allowedBindSources` (comma-separated list,
  default empty). Reject `/`, any `..` component, and relative sources; named
  volumes remain allowed. Endpoint-URI volumes keep their current semantics.
- Update `crates/components/camel-container/README.md` examples to
  the opt-in and document the breaking change; update `CONTEXT.md`.
- Add a delta spec under `specs/container/spec.md` (no canonical container spec
  exists today).

Excluded: no `#[deprecated]`, no new dependencies, no other crate changes, no
canonical spec or archive edits, no GitHub state changes.

## Acceptance criteria

- Default endpoint plus `CamelContainerVolumes=/:/host:rw` fails naming the
  header and makes no Docker create call.
- Default endpoint plus `CamelContainerImage` or exec `CamelContainerCmd` fails
  naming the header.
- `allowHeaderOverrides=true` with empty `allowedBindSources` rejects a host
  bind and accepts a named volume.
- URI-only configuration works unchanged.
- `cargo test -p camel-component-container`, clippy, fmt, workspace build/lib
  tests, architecture boundary test, `lint-doc-links`, `openspec validate
  --strict`, and `scripts/gates-local.sh` pass.

## Risk budget

Breaking change: routes that set container headers without the new opt-in now
fail closed. Acceptable because it is a pre-1.0 security fix recorded by the
`fix(container)!:` subject. Risk is limited to `camel-container`; no shared
helper moves out of the crate.
