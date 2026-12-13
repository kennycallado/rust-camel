# Proposal: watch-error-redaction

## Why

`camel run --watch` re-runs route discovery on every watched change. When a route
document fails to load, the reload pass logs the raw DSL load error at WARN with the
full text interpolated (`crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:249`,
base-commit numbering). Discovery parses and lowers documents, so that text can be a
destination-guard rejection whose rendering embeds the authored URI
(`crates/camel-dsl/src/compile.rs:2656` passes the raw URI and token text into
`destination_rejection_error`). A credential-bearing templated destination
(`https://user:pa${...}@host/...`) therefore reaches the operator log unredacted.

This violates the C3 ruling from the destination-guard work: the DSL load error is
journal-bearing text — it returns to its author and must not be echoed above `debug`
at a diagnostic boundary (ADR-0051). Mission 713 fixed the compile-boundary rendering;
the watch path was the pre-existing gap (bd rc-psohd, surfaced by mission 713's C3
audit). Four expert-bless rounds established that repairing the WARN text after it is
built from the document is unsound (each round found a new leak shape); the e_opus
ruling of 2026-12-13 adopts class-only at WARN.

## What Changes

- `camel-dsl`: `DiscoveryError::class() -> &'static str` (one fixed snake_case string
  per variant, exhaustive match with no `_` arm — a new variant breaks the build) and
  `DiscoveryError::path() -> Option<&str>` (None for `GlobPattern`, the aggregate
  `MaterializationFailures`, and `VirtualStore`).
- `camel-cli run.rs`: `flatten_discovery_error(e)` replaces the raw `to_string()`
  flattening at the watch closure — the full, unredacted error text is logged at DEBUG
  once there (DEBUG carries the unredacted text by policy, mission 713 C3), and the
  returned `RouteError` carries only the operator path and the fixed class.
- `camel-core reload_watcher.rs`: the WARN becomes the fixed shape
  `hot-reload: route discovery failed (reload aborted): {e}` plus a rustdoc contract on
  `discover_fn` ("the Err Display is logged at WARN; it MUST NOT carry document text").
  The WARN is not removed: an operator who saves a broken file still sees the aborted
  reload (visibility subject to their log filters).
- A new `cli-dev-watch` requirement pins the class-only shape and the abort semantics.

Out of scope: discovery semantics, error Display changes, the compile-boundary guard
and its messages (mission 713's blessed surface), startup-path logging (`cli-startup`,
where the full error returns to the author via stderr/exit), the dev-target/template
reload surfaces.

## Acceptance criteria

- The watch-path WARN contains only the abort report, the route file path (when the
  error has one), and a fixed class from the closed set — no document bytes in any
  shape; the full text appears at DEBUG only, at the flattening point.
- The ten credential-bearing fixtures flatten to exactly
  `Route error: <path> (<class>)` with no fixture sentinel beyond the class
  token (`hunter2`, `secret-sentinel`, `slot-tail-sentinel`, `pa${`, `${`,
  `{{`); a credential-free failure keeps the same fixed shape.
- An aborted pass leaves a seeded route running and publishes no reload outcome.
- All mission gates pass (camel-cli lane, camel-core suites, camel-dsl lane, clippy,
  fmt, log lints, openspec validate).

## Risk budget

Low. Three small surfaces (one method pair, one flatten fn, one WARN shape + rustdoc
contract); no discovery, error-type, or compile-boundary changes. The class set is
closed and build-checked; the loud text is a format over static and path strings.

## Affected crates

- `camel-dsl` (class()/path() + test), `camel-cli` (flatten + tests),
  `camel-core` (WARN shape + contract + watcher test), `AGENTS.md` (one lane row)
- Spec: `openspec/specs/cli-dev-watch` (delta)

## References

- bd rc-psohd (p2, audit from mission 713)
- e_opus ruling 2026-12-13 (`.opencode/fleet/inbox/reference/ruling-eopus-720-2026-12-13.md`)
- ADR-0051 credential redaction at diagnostic boundaries; ADR-0004 hot reload
