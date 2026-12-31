# Tasks: container-header-overrides

## camel-component-container

### Task 1.1: Endpoint parameters `allowHeaderOverrides` and `allowedBindSources`

**Files:**
- `crates/components/camel-container/src/lib.rs` (modified)

**Steps:**
1. Add `pub allow_header_overrides: bool` (with `///` doc comment) and `pub allowed_bind_sources: Vec<String>` (with `///` doc comment) to `ContainerConfig`. Add matching `#[uri_param]` fields to `ContainerUriConfig`: `#[uri_param(name = "allowHeaderOverrides", default = "false", desc = "Allow exchange headers to override endpoint configuration")] pub allow_header_overrides: bool` and `#[uri_param(name = "allowedBindSources", desc = "Comma-separated absolute host paths allowed as header-sourced bind sources")] pub allowed_bind_sources: Option<String>`.
2. Add private helper `fn parse_strict_bool_param(name: &str, value: &str) -> Result<bool, CamelError>` in `lib.rs`: accept `true`/`false` case-insensitively, otherwise return `CamelError::InvalidUri(format!("{name} must be 'true' or 'false', got '{value}'"))`.
3. Add private helper `fn normalize_absolute_path(path: &str) -> Result<String, CamelError>` in `lib.rs`: reject sources not starting with `/`, reject exactly `/`, reject any component equal to `..`; collapse repeated `/`, drop `.` components, strip trailing `/`. Error is `CamelError::InvalidUri` naming the path and reason.
4. Add private helper `fn parse_allowed_bind_sources(raw: Option<&str>) -> Result<Vec<String>, CamelError>` in `lib.rs`: `None` or all-empty entries return `Vec::new()`; split on `,`, trim each entry, skip empty; normalize every entry with `normalize_absolute_path` and map errors to `CamelError::InvalidUri` naming `allowedBindSources` and the entry.
5. In `ContainerConfig::from_uri`: parse `allowHeaderOverrides` via `parse_strict_bool_param` (default `false`), parse `allowedBindSources` via `parse_allowed_bind_sources(parts.params.get("allowedBindSources").map(String::as_str))`, and set both new fields in the returned struct.
6. Update `uri_options_count_parity` expected count from 19 to 21.

**Tests:** (executable spec — name, arrange, act, assert)
- `test_container_config_header_override_defaults`: `ContainerConfig::from_uri("container:run?image=alpine")` → `allow_header_overrides == false`, `allowed_bind_sources.is_empty()`.
- `test_container_config_parses_allow_header_overrides`: `container:run?allowHeaderOverrides=true` → true; `container:run?allowHeaderOverrides=FALSE` → false; `container:run?allowHeaderOverrides=maybe` → `Err(CamelError::InvalidUri)` whose message contains `allowHeaderOverrides`.
- `test_container_config_parses_allowed_bind_sources`: `container:run?allowedBindSources=/srv/app,/data/list/,//srv/app/./x` → `vec!["/srv/app", "/data/list", "/srv/app/x"]` (each normalized).
- `test_container_config_rejects_invalid_allowed_bind_sources`: entries `/`, `/srv/../etc`, `relative/path`, `./x`, `../x` each produce `Err(CamelError::InvalidUri)` whose message contains `allowedBindSources`.
- `normalize_absolute_path_rejects_root_parent_and_relative`: `/` and `/a/../b` and `a/b` return `Err`; `/a//b/./c/` returns `Ok("/a/b/c")`.
- `uri_options_count_parity`: `ContainerConfig::uri_options().len() == 21`.
- Command: `cargo test -p camel-component-container --lib`.

**Acceptance:**
- `cargo test -p camel-component-container --lib` passes with the new tests failing before the implementation exists.
- `cargo clippy -p camel-component-container --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.1

### Task 1.2: Header-override gate and lifecycle `containerId` fallback

**Files:**
- `crates/components/camel-container/src/lib.rs` (modified)

**Steps:**
1. Add private constant in `lib.rs`: `const GATED_HEADER_OVERRIDES: [&str; 7] = [HEADER_ACTION, HEADER_IMAGE, HEADER_VOLUMES, HEADER_CMD, HEADER_CONTAINER_ID, HEADER_NETWORK, HEADER_CONTAINER_NAME];`
2. Add private helper `fn enforce_header_override_gate(exchange: &Exchange, config: &ContainerConfig) -> Result<(), CamelError>`: when `config.allow_header_overrides` is true return `Ok(())`; otherwise iterate `GATED_HEADER_OVERRIDES`, and on the first `exchange.input.header(name).is_some()` return `Err(CamelError::ProcessorError(format!("{} header override is disabled; set allowHeaderOverrides=true on the endpoint to accept it", name)))`.
3. Call `enforce_header_override_gate(&exchange, &config)?;` in `ContainerProducer::call` as the first statement inside the async block, before reading `HEADER_ACTION` or dispatching any handler.
4. Add private helper `fn resolve_lifecycle_container_id(exchange: &Exchange, config: &ContainerConfig, operation_name: &str) -> Result<String, CamelError>`: read `exchange.input.header(HEADER_CONTAINER_ID)` string, then fall back to `config.container_id.clone()`, else return `CamelError::ProcessorError(format!("{} header or containerId param is required for {} operation", HEADER_CONTAINER_ID, operation_name))`; change `handle_lifecycle` to take `config: &ContainerConfig` (not `_config`) and use this helper. Keep `HEADER_ACTION` behavior unchanged when the gate passes.

**Tests:** (executable spec — name, arrange, act, assert)
- `enforce_header_override_gate_rejects_each_gated_header`: for every name in `GATED_HEADER_OVERRIDES`, build default `ContainerConfig` and an exchange with that header set to `"x"` → `Err(ProcessorError)` whose message contains the exact header name.
- `enforce_header_override_gate_allows_when_enabled`: `container:run?allowHeaderOverrides=true` config, exchange with all seven headers → `Ok(())`.
- `enforce_header_override_gate_ignores_case_variant`: default config, exchange header key `camelcontainervolumes` → `Ok(())`.
- `enforce_header_override_gate_rejects_result_container_id`: exchange with `CamelContainerId` from a prior run and default config → `Err` naming `CamelContainerId`; with `allowHeaderOverrides=true` → `Ok(())`.
- `resolve_lifecycle_container_id_falls_back_to_config`: `container:stop?containerId=x` config, exchange without header → `Ok("x")`; exchange with header `"h"` → `Ok("h")`; config without id and no header → `Err` naming `CamelContainerId`.
- Command: `cargo test -p camel-component-container --lib`.

**Acceptance:**
- Gate and lifecycle tests fail red because the gate/fallback symbols do not exist before implementation.
- `cargo test -p camel-component-container --lib` passes.
- `cargo clippy -p camel-component-container --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.

- [x] 1.2

### Task 1.3: Header-sourced volume classifier `parse_header_volumes`

**Files:**
- `crates/components/camel-container/src/lib.rs` (modified)

**Steps:**
1. Add private helper `fn is_valid_volume_name(source: &str) -> bool`: true when `source.len() >= 2`, the first byte is ASCII alphanumeric, every byte is ASCII alphanumeric or `_`, `.`, `-`, and `source` is not exactly `..`.
2. Add private helper `fn parse_header_volumes(volumes_str: &str, allowed_bind_sources: &[String]) -> Result<(Vec<String>, Vec<String>), CamelError>` in `lib.rs` using the classification in `design.md` ("Volume classification and host-bind gate"): 3 segments require mode `ro`/`rw`; 2 segments with second `ro`/`rw` are anonymous; other 2 segments are binds; 1 segment is anonymous; `>3` segments or invalid mode fail with `ProcessorError` naming the entry. For each bind source: `is_valid_volume_name(source)` allows it; otherwise source starting with `/` must pass `normalize_absolute_path` (reject `/` and `..`) and must equal an allowed entry or start with `entry + "/"`; otherwise return `ProcessorError(format!("CamelContainerVolumes entry '{}': {}", entry, reason))` where reason is one of `root source / is not allowed`, `source contains '..'`, `relative or invalid bind source`, or `host bind source is outside allowedBindSources`. Empty entries skipped; empty result is `(vec![], vec![])`.
3. Keep `parse_volume_str` unchanged for endpoint-URI volumes.

**Tests:** (executable spec — name, arrange, act, assert)
- `parse_header_volumes_allows_named_volume_with_empty_allowlist`: `data:/var/lib/data` with `&[]` → binds `["data:/var/lib/data"]`, no error.
- `parse_header_volumes_rejects_host_bind_with_empty_allowlist`: `/:/host:rw` and `/etc:/etc:ro` with `&[]` → `Err(ProcessorError)` whose message contains `CamelContainerVolumes entry '<entry>'` and the entry text.
- `parse_header_volumes_rejects_root_parent_relative`: `/:/h:rw`, `/srv/../etc:/h`, `./x:/y`, `../x:/y`, `x/y:/z`, `~/x:/y`, `~:/y` each → `Err(ProcessorError)` whose message contains the exact entry.
- `parse_header_volumes_allows_only_listed_component_prefix`: allowlist `["/srv/app"]`: `/srv/app/data:/ctr` → `Ok`; `/srv/application:/ctr` → `Err` whose message contains the entry; `/etc:/ctr` → `Err`.
- `parse_header_volumes_normalizes_before_match`: allowlist `["/srv/app"]`: `//srv/app/./x:/ctr` → `Ok` with source as written in bind string `//srv/app/./x:/ctr`.
- `parse_header_volumes_rejects_one_char_volume_name`: `a:/x` with `&[]` → `Err(ProcessorError)`.
- `parse_header_volumes_accepts_anonymous_paths`: `/tmp/cache,/tmp/logs:ro` → binds empty, anonymous contains both paths.
- `parse_header_volumes_rejects_malformed_entry`: `/a:/b:badmode` and `/a:/b:rw:extra` → `Err(ProcessorError)` naming the entry.
- `parse_header_volumes_accepts_named_bind_with_mode`: `data:/x:ro` → binds `["data:/x:ro"]`.
- Command: `cargo test -p camel-component-container --lib`.

**Acceptance:**
- All listed tests fail before implementation and pass after it.
- `cargo clippy -p camel-component-container --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.

- [x] 1.3

### Task 1.4: Handler-level Docker seam and red-first handler proofs

**Files:**
- `crates/components/camel-container/src/lib.rs` (modified)

**Steps:**
1. Add private `#[async_trait] trait ContainerDockerClient: Send + Sync` in `lib.rs` with methods: `async fn image_exists(&self, image: &str) -> Result<bool, CamelError>`; `async fn pull_image(&self, image: &str, timeout_secs: u64) -> Result<(), CamelError>`; `async fn create_container(&self, name: &str, body: ContainerCreateBody) -> Result<String, CamelError>`; `async fn start_container(&self, id: &str) -> Result<(), CamelError>`; `async fn stop_container(&self, id: &str) -> Result<(), CamelError>`; `async fn remove_container(&self, id: &str) -> Result<(), CamelError>`; `async fn create_exec(&self, container_id: &str, config: bollard::exec::CreateExecOptions) -> Result<String, CamelError>`; `async fn run_exec(&self, exec_id: &str, detach: bool) -> Result<ExecRunOutcome, CamelError>`.
2. Add private enum `enum ExecRunOutcome { Detached, Completed { output: String, exit_code: i64 } }` and implement `ContainerDockerClient` for `bollard::Docker` using the existing bollard calls and existing error strings from `handle_run`/`handle_exec`.
3. Make `ensure_image_available`, `handle_run`, `handle_exec`, and `handle_lifecycle` generic over `D: ContainerDockerClient + ?Sized` with `docker: &D`. Add private `enum DispatchOutcome { Handled, Deferred(ProducerOperation, String) }` and private `async fn dispatch_producer<D: ContainerDockerClient + ?Sized>(docker: &D, config: &ContainerConfig, exchange: &mut Exchange) -> Result<DispatchOutcome, CamelError>`: call `enforce_header_override_gate(exchange, config)?`, resolve `operation_name` from `HEADER_ACTION` then `config.operation`, parse with `parse_producer_operation`, dispatch `Run` to `handle_run`, `Start`/`Stop`/`Remove` to `handle_lifecycle`, `Exec` to `handle_exec` and return `Handled`; for `List` and all `Network*` variants return `Deferred(operation, operation_name)` without calling Docker. In `ContainerProducer::call`, replace its gate/operation/match block with a call to `dispatch_producer(&docker, &config, &mut exchange).await?`; the `Deferred` arm runs the existing concrete `handle_list` / `handle_network_*` calls against `&docker`.
4. In `handle_run`: resolve metadata via `resolve_container_name`; for volumes, when `exchange.input.header(HEADER_VOLUMES)` yields a string call `parse_header_volumes(raw, &config.allowed_bind_sources)?`; otherwise parse `config.volumes` with `parse_volume_str` as today. Return the parsed binds and anonymous volumes to `create_container`.
5. In `handle_exec`: resolve container id and cmd from headers/config as today (gate already ran), call `create_exec`, then `run_exec`; map `Completed` to the existing body/exit-code/result headers and `Detached` to the existing exec-id/container-id headers.
6. Add `struct RecordingDocker` inside `#[cfg(test)] mod tests` implementing `ContainerDockerClient` with fields `image_present: bool`, `calls: Mutex<Vec<String>>`, `create_binds: Mutex<Vec<String>>` and constructor `fn new(image_present: bool) -> Self`. Call records: `image_exists:<image>`, `pull:<image>`, `create:<name>`, `start:<id>`, `stop:<id>`, `remove:<id>`, `create_exec:<container_id>`, `run_exec:<exec_id>`. `image_exists` returns `image_present`; `create_container` records `create:<name>`, pushes each `body.host_config` bind into `create_binds`, returns `"mock-id"`; `start_container`/`stop_container`/`remove_container`/`create_exec` record and succeed; `pull_image` records and returns `Ok(())`; `run_exec` records and returns `ExecRunOutcome::Completed { output: "ok".into(), exit_code: 0 }`. Also add `fn mock_calls(mock: &RecordingDocker) -> Vec<String>` cloning the calls. Tests that drive `handle_run` (through `dispatch_producer`) to success call `untrack_container("mock-id")` after assertions so the global tracker is not left with a fake ID.

**Tests:** (executable spec — name, arrange, act, assert)
- `handler_run_default_rejects_volumes_header_without_docker_call`: default `container:run?image=nginx` config, exchange `CamelContainerVolumes=/:/host:rw`, `RecordingDocker::new(true)` → `dispatch_producer(&mock, &config, &mut exchange).await` is `Err(ProcessorError)` whose message contains `CamelContainerVolumes`, and `mock_calls(&mock).is_empty()`.
- `handler_run_default_rejects_image_header_without_docker_call`: default `container:run` config, exchange `CamelContainerImage=alpine` → `dispatch_producer` returns `Err` whose message contains `CamelContainerImage`, no mock calls.
- `handler_exec_default_rejects_cmd_header_without_docker_call`: default `container:exec?containerId=c1` config, exchange `CamelContainerCmd=sh` → `dispatch_producer` returns `Err` whose message contains `CamelContainerCmd`, no mock calls.
- `handler_run_opt_in_empty_allowlist_rejects_host_bind_accepts_named_volume`: `RecordingDocker::new(true)`; `container:run?image=nginx&allowHeaderOverrides=true` config; first exchange `CamelContainerVolumes=/:/host:rw` → `dispatch_producer` returns `Err` whose message contains `CamelContainerVolumes`, no create call; second exchange `CamelContainerVolumes=data:/var/lib/data` → `Ok(DispatchOutcome::Handled)`, `create_binds` contains `data:/var/lib/data`, exchange header `CamelContainerId` equals `"mock-id"`.
- `handler_run_uri_volumes_unchanged_under_default`: `RecordingDocker::new(true)`; default `container:run?image=nginx&volumes=/host/html:/usr/share/nginx/html:ro` config, no gated header → `dispatch_producer` returns `Ok(DispatchOutcome::Handled)`, `create_binds` contains `/host/html:/usr/share/nginx/html:ro`.
- `handler_run_opt_in_allowed_bind_source_accepts`: `RecordingDocker::new(true)`; `container:run?image=nginx&allowHeaderOverrides=true&allowedBindSources=/srv/app` config, exchange `CamelContainerVolumes=/srv/app/data:/ctr` → `dispatch_producer` returns `Ok(DispatchOutcome::Handled)`, `create_binds` contains `/srv/app/data:/ctr`.
- `handler_sequential_result_header_gated_then_opt_in_proceeds`: `RecordingDocker::new(true)`; run default `container:run?image=nginx` with no header via `dispatch_producer` → `Ok(DispatchOutcome::Handled)` and exchange now carries `CamelContainerId=mock-id`; `dispatch_producer(&mock, &stop_default_config, &mut exchange).await` → `Err` whose message contains `CamelContainerId` and no `stop:` call; then `dispatch_producer(&mock, &stop_opt_in_config, &mut exchange).await` → `Ok(DispatchOutcome::Handled)` and `mock_calls` contains `stop:mock-id`.
- `handler_exec_uri_only_default_succeeds`: `RecordingDocker::new(false)`; default `container:exec?containerId=c1&cmd=echo hi` config, exchange without gated headers → `dispatch_producer` returns `Ok(DispatchOutcome::Handled)`, `mock_calls` contains `create_exec:c1` and a `run_exec:` entry, exchange body equals `"ok"`, and `CamelContainerExitCode` equals `0`.
- `handler_gate_fires_before_operation_resolution`: `RecordingDocker::new(false)`; default `container:run?image=nginx` config, exchange `CamelContainerAction=bogus` → `dispatch_producer` returns `Err(ProcessorError)` whose message contains `CamelContainerAction` and does not contain `Unknown container operation`, with `mock_calls(&mock).is_empty()`.
- `handler_lifecycle_stop_uses_config_container_id_without_header`: `RecordingDocker::new(false)`; default `container:stop?containerId=x` config, exchange without gated headers → `dispatch_producer` returns `Ok(DispatchOutcome::Handled)`, `mock_calls` contains `stop:x`.
- Command: `cargo test -p camel-component-container --lib`.

**Acceptance:**
- Each red test fails before the handler seam/gate wiring exists; all pass after.
- `cargo test -p camel-component-container` exits 0.
- `cargo clippy -p camel-component-container --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.

- [x] 1.4

### Task 1.5: README and CONTEXT documentation

**Files:**
- `crates/components/camel-container/README.md` (modified)
- `crates/components/camel-container/CONTEXT.md` (modified)

**Steps:**
1. In `README.md` URI Options table add `allowHeaderOverrides` (default `false`) and `allowedBindSources` (default empty, comma-separated absolute host paths).
2. In `README.md` Input Headers section, state the headers are honored only when `allowHeaderOverrides=true`; when false any of the seven present fails the producer naming the header. Add a warning that with the opt-in `CamelContainerAction` can change the operation and the other headers supply image, volumes, command, id, network, and name, and that named volumes stay allowed even though an operator-created named volume can itself be a bind; document the breaking change, that a sequential container route needs the opt-in on downstream producers, and that host binds from headers require `allowedBindSources` (`/`, `..`, relative sources rejected).
3. Update every README route example that sets a container input header to include `allowHeaderOverrides=true` on the endpoint URI (custom name, dynamic operation, exec, network examples); update the volume section to show `allowedBindSources` for header-sourced host binds.
4. In `CONTEXT.md` add Language entries for `allowHeaderOverrides`, `allowedBindSources`, and the header-override gate (ADR-0032 trust boundary), and an example dialogue explaining the fail-closed default and the result-header consequence.
5. Do not edit out-of-scope files. Record in the park report that `crates/camel-test/tests/container_test.rs`, `examples/container-example/src/main.rs`, and `examples/container-nginx/routes/route.yaml` need a follow-up update (mission order forbids `bd create`, so the parent/human files it).

**Tests:** (executable spec — name, arrange, act, assert)
- `readme_documents_opt_in`: grep `crates/components/camel-container/README.md` for `allowHeaderOverrides` and `allowedBindSources` → both present; no example sets any of `CamelContainerAction`, `CamelContainerImage`, `CamelContainerVolumes`, `CamelContainerCmd`, `CamelContainerId`, `CamelContainerNetwork`, `CamelContainerName` on a `container:` URI lacking `allowHeaderOverrides=true`.
- `context_documents_gate`: grep `CONTEXT.md` for `allowHeaderOverrides` and `allowedBindSources` → both present.
- Command: `cargo xtask lint-doc-links`.

**Acceptance:**
- `cargo xtask lint-doc-links` exits 0.
- Grep checks above pass.
- `cargo fmt --check --all` exits 0.

- [x] 1.5
