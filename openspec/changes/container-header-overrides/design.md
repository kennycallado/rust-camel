# Design: container-header-overrides

## Approach

### Header inventory (probe)

Configuration inputs read from the exchange (`Exchange::input.header`, exact
case like every existing read in the crate):

| Header | Read sites | Also written as result |
| --- | --- | --- |
| `CamelContainerAction` | `ContainerProducer::call` | no |
| `CamelContainerImage` | `handle_run` | no |
| `CamelContainerVolumes` | `handle_run` | no |
| `CamelContainerCmd` | `handle_exec` | no |
| `CamelContainerId` | `handle_lifecycle`, `handle_exec`, `handle_network_connect`, `handle_network_disconnect` | yes (`handle_run`, `handle_exec`) |
| `CamelContainerNetwork` | `handle_network_connect`, `handle_network_disconnect`, `handle_network_remove` | yes (`handle_network_create`) |
| `CamelContainerName` | `resolve_container_name` (`handle_run`, `handle_network_create`) | no |

Output-only headers: `CamelContainerActionResult`, `CamelContainerExecId`,
`CamelContainerExitCode`, `CamelContainerLogStream`, `CamelContainerLogTimestamp`.

### Default-false rule and result headers

`ContainerProducer::call` runs `enforce_header_override_gate(&exchange, &config)`
before resolving the operation and before any Docker client call. When
`allow_header_overrides` is false, it checks the seven names in order with
`exchange.input.header(name)`; the first present header fails with
`ProcessorError` naming that header. No operation is exempt.

Result headers are gated headers on the input side. `handle_run` writes
`CamelContainerId`; a downstream `container:start` with the default rejects it.
`handle_network_create` writes `CamelContainerNetwork`; a downstream
`network-connect` with the default rejects it. Consumers also stamp result headers
(`CamelContainerId` on logs), so `container:logs` into a default container
producer fails.
This is not a conflict with the ruling: the ruling names these headers and
requires failure when an exchange carries one with the option off. The gate
runs only at entry, so a producer's own output never re-triggers it. Header
lookup stays exact case (`Message::header`), matching the crate's existing
header semantics; case variants are not overrides.

### Lifecycle endpoint fallback

`handle_lifecycle` (`start`/`stop`/`remove`) currently ignores `config` and
requires `CamelContainerId` from the header, even though the `containerId` URI
parameter exists. With the gate off, those operations have no endpoint value
to win with. Fix: `handle_lifecycle` falls back to `config.container_id`, the
same pattern as `handle_exec` and the network handlers. Then
`container:stop?containerId=x` works at the default with no gated header, and
`examples/camel-cli-run/routes/jms.yaml:37` works unchanged.

### What the opt-in opens

With `allowHeaderOverrides=true`, `CamelContainerAction` can change any
endpoint's operation (for example a stop endpoint can become `run` or `exec`)
and the other six headers supply the image, volumes, command, id, network, and
name. The README warning states this and that a sequential container route needs
the opt-in on every producer that reads a prior producer's result header.

### Parameter parsing (probe)

sql `allowDynamicQuery` uses a strict boolean parser (`true`/`false`,
case-insensitive, `InvalidUri` otherwise). The container crate parses list
parameters (`ports`, `env`, `volumes`) as comma-separated strings, trimmed,
empty items skipped, percent-decoded by `parse_uri`. New parameters follow both:

- `allowHeaderOverrides`: boolean, default `false`, strict parse.
- `allowedBindSources`: comma-separated list, default empty; each entry is
  trimmed and empty items skipped. Each entry must be an absolute Unix path,
  not `/`, with no `..` component; an invalid entry fails `from_uri` with
  `InvalidUri`.

Both are added to `ContainerUriConfig` (`#[uri_param]`) and `ContainerConfig`;
`uri_options_count_parity` moves from 19 to 21.

### Volume classification and host-bind gate (probe)

`parse_volume_str` splits each comma entry on `:`. Three segments (`src:dst:mode`)
and two segments whose second field is not `ro`/`rw` are binds; two segments
whose second field is `ro`/`rw` and one segment are anonymous container paths.
That classification is ambiguous for two-segment binds (`data:/var/lib/data`
versus `/etc:/etc`). For header-sourced volumes a new
`parse_header_volumes(volumes_str, allowed_sources) -> Result<(binds, anon), CamelError>`
classifies every bind source:

- Named volume: source matches Docker's volume-name rule
  `[A-Za-z0-9][A-Za-z0-9_.-]+` (at least two characters) and is not `.` or
  `..`. Allowed without `allowedBindSources`.
- Host path: source starts with `/`. Reject exactly `/` and any `..` component.
  Normalize lexically (collapse repeated `/`, drop `.` components, strip
  trailing `/`; no filesystem canonicalization). Allowed only when the
  normalized source equals a normalized `allowedBindSources` entry or starts
  with `entry + "/"` (path-component prefix, not string prefix). Residual: a
  symlink inside an allowed directory can point outside it, and a named
  volume may be an operator-created `local` volume with `o=bind`; both are
  accepted because the operator owns the allowed directories and the volume
  set.
- Anything else (relative `./x`, `../x`, `x/y`, `~`, `\`, Windows drive
  letters) is rejected as a relative or invalid source.
- Malformed entries and invalid modes fail with `ProcessorError` naming the
  entry; no silent skip for header-sourced strings.

Anonymous container paths are unchanged. Endpoint-URI volumes keep
`parse_volume_str` and its current semantics; only header-sourced strings use
`parse_header_volumes`.

### P-24 probe (advisory wording)

- JMS `apply_jms_headers` copies `msg.headers` keys verbatim (`headers.rs:42`),
  so header-name case is preserved.
- RabbitMQ `headers::inbound` inserts `name.as_str().to_string()` from the AMQP
  `FieldTable` verbatim (`headers.rs:108`), so case is preserved.
- Kafka `build_exchange` does not copy arbitrary record headers into exchange
  headers; only fixed `CamelKafka*` headers and otel trace context are set.
  There is no Kafka path to `CamelContainer*` headers today.

### Handler-level test seam (probe)

No existing mock seam: `handle_run`/`handle_exec` take concrete
`bollard::Docker`. The minimal seam is a private `#[async_trait]` trait
`ContainerDockerClient` with the run/exec calls (`image_exists`, `pull_image`,
`create_container`, `start_container`, `remove_container`, `create_exec`,
`run_exec`), implemented for `Docker`. `handle_run` and `handle_exec` are
generic over `D: ContainerDockerClient + ?Sized`; the producer passes `&Docker`.
A test `RecordingDocker` records calls and returns canned values, proving no
Docker call occurs on rejection and that an accepted named volume reaches
`create_container`. No new dependency (`async-trait` is already used).

### Crate ownership and out-of-scope impact

All changes live in `crates/components/camel-container/src/lib.rs`,
`README.md`, and `CONTEXT.md`. Single phase; size rules pass (one crate, one
subsystem, three ADDED requirements).

The mission order limits the allowed scope to `crates/components/camel-container/**`
and `openspec/changes/container-header-overrides/**`. The following files
outside that scope use gated headers on default endpoints and will need a
follow-up update (not edited here): `crates/camel-test/tests/container_test.rs`
(the CI docker lane), `examples/container-example/src/main.rs`, and
`examples/container-nginx/routes/route.yaml`. `examples/camel-cli-run/routes/jms.yaml`
uses `container:start?containerId=...`, which the lifecycle fallback above
makes work without headers.

## Affected crates

- `camel-component-container`: config params, header gate, header volume
  classifier, test seam, tests, README, CONTEXT.

## Architecture boundaries

Component-only data-plane adapter. No Runtime, DSL, or control-plane change.
Enforces ADR-0032 at the exchange-to-Docker boundary as an off-by-default
security opt-in, a primary capability surface like `allowDynamicQuery` in
`camel-sql` (not an ADR-0090 compatibility-register entry).

## Alternatives considered

- Ignoring gated headers when off: rejected by the ruling; hides misrouted
  dynamic routes.
- Exempting result headers (`CamelContainerId`, `CamelContainerNetwork`):
  rejected; the ruling names them and a silent exemption weakens the gate.
- Filtering at route level: rejected; the component owns the boundary and must
  fail closed without operator route changes.
