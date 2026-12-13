# Design: watch-error-redaction

## Approach

Class-only at WARN (e_opus ruling 2026-12-13). The WARN text is no longer
built from the document at all: the typed `DiscoveryError` is flattened at the
CLI boundary into an operator path plus a fixed class from a closed set, and
the reload pass logs that flattened Display verbatim. Three small changes, no
redaction heuristics:

1. **camel-dsl**: `DiscoveryError::class(&self) -> &'static str` — one fixed
   snake_case string per variant, exhaustive match with NO `_` arm so a new
   variant breaks the build — and `DiscoveryError::path(&self) -> Option<&str>`
   (the operator glob path; `None` for `GlobPattern` and the aggregate
   `MaterializationFailures`; `VirtualStore` carries no path either).
2. **camel-cli run.rs**: `flatten_discovery_error(e) -> CamelError` —
   (a) `tracing::debug!(error = %e, "hot-reload: route discovery error detail")`,
   the only place the full text is logged, and (b) returns
   `RouteError(format!("{} ({})", path.unwrap_or("<multiple files>"), e.class()))`.
   `var_name`, `route_id`, `pattern`, `extension`, error, and source strings
   never enter the returned text. The watch closure's `map_err` calls it.
3. **camel-core reload_watcher.rs**: the WARN becomes the fixed shape
   `"hot-reload: route discovery failed (reload aborted): {e}"` plus a rustdoc
   contract on `discover_fn` ("the Err Display is logged at WARN; it MUST NOT
   carry document text"). `loud_reload_error_text` and its 6 tests are
   DELETED; no redaction heuristics remain.

Property: on the CLI watch path, WARN = fixed prefix + `"Route error: "` +
operator path + `&'static` class. True by construction — the loud text is a
format over two `&'static`/path strings, not over the error Display's detail.

### The pivot (four-round history)

Three gate rounds each found a new leak shape because every candidate renderer
still built the WARN text from the document and then tried to repair it:
mask-only left the token echo (round 1); occurrence-count echo suppression
leaked clipped slots at the 256-byte cap and `?`-truncation (round 2);
post-mask slot annihilation leaked the credential prefix before a clipped slot
and the slot tail after an `@`-inside-slot (round 3); the raw-prefix
introducer cut leaked query credentials in scheme-less URIs
(`kafka:orders?…&password=hunter2`) and protocol-relative/backslash
authorities (round 4). Shape-chasing the masked output is unsound in general:
the fix is to stop deriving the loud text from document bytes. The boundary is
the flattening point (`run.rs`, where the typed `DiscoveryError` is still
structured) — that is where the class and the operator path live, so that is
where the loud text is built. `redact_url` is not involved: it redacts
endpoint-URI diagnostics elsewhere and is the wrong tool for an error message.

DEBUG carries the unredacted text by policy (mission 713 C3).

### Site survey — where the watch/reload path surfaces a DSL load error

| Site | Surface | Disposition |
|---|---|---|
| `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:253-256` (worktree; base-commit `:249`) | `warn!("hot-reload: route discovery failed …")` — discovery-failure inside the reload pass | **Fix site (WARN shape + discover_fn contract).** The Display it renders is the flattened `RouteError` from the CLI. |
| `crates/camel-cli/src/commands/run.rs:567` (base-commit) | the `map_err` flattening point | **Fix site (`flatten_discovery_error`):** the DEBUG log + class-only flattening live here. |
| `crates/camel-dsl/src/discovery.rs` | `DiscoveryError` | **Fix site (`class()`/`path()`):** the closed class set. |
| `reload_watcher.rs:739` (base-commit numbering) | `warn!("hot-reload: reload pass failed: {err}")` | Surveyed, no change: every current pass path returns `Ok` (discovery failure and `runtime_route_ids` failure both return `PassOutcome::aborted_pass()`; action errors are collected, not propagated). The `Err` arm is defensive and carries no DSL load text today. |
| `reload_watcher.rs:306` (base-commit numbering) | per-action `warn!("hot-reload: error on route '{}' ({}): {}")` | Surveyed, no change: rebuild/restart errors come from the compile boundary, whose rejection rendering is already redacted (mission 713's `render_rejection`), or from system failures. Not load errors. Probed with the R3/R4 fixtures — see Q4. |
| `reload_watcher.rs:770` (base-commit numbering) | dev-target dispatch `Err(err)` arm | Surveyed, no change: system/dispatch errors, no document bytes. |
| `run.rs` (watch spawn) | `error!("File watcher failed: {}", e)` | Surveyed, no change: fires only when `watch_and_reload` itself returns `Err` — watcher/system failures. |
| `reload_watcher.rs:203, 259, 434, 451, 676, 708`; `drain.rs:79`; `reload_actions.rs:328` | other reload WARNs | Surveyed, no change: system-scope messages. No document bytes. |

Line references are base-commit numbers (`f4db92b24`) unless marked worktree.

### Q4 re-checks (pre-STAGE-3, per the ruling)

- **(a)** `reload_watcher.rs:306` (base) per-action WARN probed with the
  R3/R4 URI fixtures through mission 713's `render_rejection` (the only
  producer of route-error text on that path); no bd filed unless it leaks.
- **(b)** `camel-test/tests/hot_reload_integration.rs` asserts nothing on the
  old WARN text (grep: no `route discovery failed` / `Route error`
  assertions) — no fixture updates needed.
- **(c)** Boot path confirmed: startup discovery failure returns
  `LifecycleFailure::Discovery(e)` to `main`, which reports to stderr and
  exits (`report_cli_failure_and_exit`) — the full error returns to the
  author, not a WARN.
- **(d)** `cargo test -p camel-dsl` added to the touched-lane set in
  `AGENTS.md ## COMPONENT LANES`.

### Tests (one per scenario, Q2)

1. **camel-cli (`run_tests.rs`)** — the ten credential fixtures (as
   `DiscoveryError::Yaml { path: "routes/api.yaml", error: <fixture text> }`)
   through `flatten_discovery_error` under `capture_logs` (fmt, INFO floor):
   the returned error Display equals exactly
   `Route error: routes/api.yaml (yaml_parse)`; no fixture sentinel
   (`hunter2`, `secret-sentinel`, `slot-tail-sentinel`, `pa`, `${`, `{{`)
   appears in the capture. The callsite-interest guard
   (`ensure_global_tracing_default`, the `route_controller_trait_tests.rs`
   pattern) runs before each capture.
2. **camel-cli (`run_tests.rs`)** — level-aware DEBUG proof: the full fixture
   text is present under `capture_debugs_with_span_records` (DEBUG+) and
   absent under `capture_logs` (INFO floor) for the namespace and gen-4
   query-credential fixtures.
3. **camel-cli (`run_tests.rs`)** — credential-free fixture
   (`Yaml { path: "routes/broken.yaml", error: "unknown field 'mode'" }`)
   flattens to exactly `Route error: routes/broken.yaml (yaml_parse)`.
4. **camel-core (`reload_watcher.rs` tests)** — watcher abort test: seeded
   route applied by pass 1 (stateful stub `discover_fn`), failing pass 2;
   asserts the WARN line shape (fixed prefix + `Route error: <path>
   (<class>)`), `runtime_route_ids()` still contains the seed, and the
   recording publish closure holds exactly the pass-1 entry. Reuses the
   existing scaffolding (`watch_and_reload_with_barriers`, `await_ready`,
   `await_version_after`, `stop_watcher`, real temp dir + fs writes after the
   barrier).
5. **camel-dsl (`discovery.rs` tests)** — `class()` strings are distinct and
   contain no `{` or `:`; `path()` is `None` for `GlobPattern`,
   `MaterializationFailures`, and `VirtualStore`.

All watcher/CLI capture tests call the binary-local tracing-interest guard
before each capture (`docs/testing/tracing-capture-guards.md`).

## Affected crates

- `camel-dsl`: `DiscoveryError::class()`/`path()` + unit test. Closed-set
  additions to the error API; no error-type changes, no Display changes.
- `camel-cli`: `flatten_discovery_error` + watch-closure wiring + `run_tests.rs`
  tests.
- `camel-core`: reload_watcher WARN shape + `discover_fn` rustdoc contract +
  the scenario-4 watcher test; renderer deleted.
- `AGENTS.md`: one lane row (`camel-dsl`).

## Architecture boundaries

Runtime bounded context (camel-core `hot_reload` slice, ADR-0004 atomic swap)
and the CLI command boundary. The compile-boundary guard (mission 713's
`render_rejection`) is untouched. No new ports, no cross-crate behavior change
beyond the three named surfaces; the `DiscoveryError` type gains methods only.
