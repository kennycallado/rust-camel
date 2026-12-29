# camel-component-exec

## Language

**Profile**:
A named, pre-configured capability bundle (executable + arg-policy + env + cwd + caps)
pinned at startup. The unit of allowlisting. Referenced by endpoint URI as `exec:{name}`.
_Avoid_: task, command, action (too generic; a Profile is a config-time concept)

**ExecBundle**:
The `ComponentBundle` impl that owns `[components.exec]` in TOML. Calls
`ExecGlobalConfig::validate()` for fail-fast startup validation (canonical pinning,
cwd confinement, dup-check). Registers `ExecComponent` via `register_all`.
_Avoid_: plugin, package

**ExecComponent**:
The `Component` impl (scheme `"exec"`). Owns `Arc<ExecGlobalConfig>`. Creates
`ExecEndpoint`s from URIs, verifying the requested profile exists at endpoint
creation time (not deferred to produce). It parses the URI query before it
creates the endpoint: `resultBody=json|stdout` (default `json`), and an unknown,
duplicate, or malformed option fails closed with the URI redacted through
`redact_url_fail_closed`.
_Avoid_: executor, runner

**ExecEndpoint**:
An endpoint bound to a specific profile name. Holds `Arc<ExecGlobalConfig>` and
creates `ExecProducer` instances.
_Avoid_: command endpoint, job endpoint

**ExecProducer**:
The `Service<Exchange>` impl that runs the enforcement flow: resolve args,
arg-policy eval, shell reject, env build, cwd confinement, stdin cap, semaphore
acquire, spawn+timeout+drain, result population, metrics+audit. Materialized-only
in v1. `resultBody=stdout` swaps the `ExecResult` JSON body for
`Body::Bytes(stdout)` (the truncated bytes when stdout was truncated); the
headers do not change. After the child exits, the producer limits the pipe drain
to the remaining deadline, with a short grace floor that is a minimum budget and
never an added extension when time remains; on expiry with unfinished stdout or
stderr, it signals the process group on Linux while the child is unreaped,
aborts the drain, reports `timed_out` with the retained output, and releases
the permit on every path. The Linux post-exit group signal requires that the
producer owns child reaping exclusively: no `SIGCHLD=SIG_IGN` or `SA_NOCLDWAIT`,
and no external `waitpid` on the spawned child. While the child stays an
unreaped zombie, its pid and process-group id cannot be reused, so the group
signal is safe. A host that auto-reaps children (`SIGCHLD=SIG_IGN` or
`SA_NOCLDWAIT`), or that reaps the spawned child through another waiter, is
unsupported and MUST NOT use the `exec` component. On a supported host, when
Linux pidfd is unavailable (setup failure or readiness failure) or on a
non-Linux platform, the reaping fallback skips only the post-exit group signal;
bounded return and permit release still hold, and a stdin-only expiry preserves
the exit code.

**Post-exit drain bound (Windows residual):** The bound guarantees bounded
return and permit release on all platforms. On Windows, aborting a drain task
can leave a Tokio blocking-pool worker in a pipe read or write until the
descendant that holds the pipe closes it. This is an accepted residual; Job
Objects (post-v1) remove it (tracked as a follow-up to rc-bqq9f).
_Avoid_: command runner, process executor

**ArgPolicy**:
Per-element argument validation (any/exact/prefix). Applied to every element of
the `CamelExecArgs` header array. Default (omitted) = deny all non-empty args.
Regex deferred to post-v1.
_Avoid_: arg filter, arg validator

**deny_flags**:
Optional flag denylist applied FIRST with broad prefix match (e.g., `--` matches
any flag starting with `--`). Always wins over `allow` — an arg matching both is
denied.
_Avoid_: flag blocklist, denied args

**EnvPolicy**:
Three-layer env construction: `allow` (host env var names to inherit), `set`
(explicit KEY=VALUE), then `global.deny_env` glob patterns applied LAST (always
win). Host env is NOT inherited by default — child starts empty.
_Avoid_: env config, environment

**deny_env**:
Global env-var deny globs applied LAST over every profile. Default patterns
(`LD_*`, `DYLD_*`, `PYTHONPATH`, `RUSTFLAGS`, `GIT_*`, `SSH_AUTH_SOCK`, `*_TOKEN`,
`*_KEY`) block library-preload and secret-leakage vectors. `PATH` is opt-in.
_Avoid_: env blacklist, secret filter

**Canonical executable / pin**:
The executable resolved once at startup validation; reused at runtime (no PATH
re-scan). NOT canonicalized via `std::fs::canonicalize()` — multi-call binary
compat (BusyBox/uutils) requires preserving the symlink path as `argv[0]`.
_Avoid_: resolved path, locked binary

**Non-error outcome**:
Timeout and exit-code-not-in-accepted-list return `Ok(exchange)` with result JSON
+ headers (not `Err`). Only pre/during-spawn failures are `Err`. Routes branch on
`CamelExecExitAccepted` via `choice()`.
_Avoid_: partial error, soft error

**ExecResult**:
Materialized result placed in the exchange body as JSON. Contains `exit_code`,
base64 `stdout`/`stderr`, `timed_out`, `duration_ms`, `profile`, and truncation
flags. `#[non_exhaustive]`.
_Avoid_: command result, process output

**Fail-closed**:
Refuses to execute unless profiles are explicitly configured. Zero-profiles config
fails `validate()` at startup (ADR-0033). No "default profile" or "allow all" mode.
_Avoid_: secure by default, safe mode

**Cwd confinement**:
`working_dir` validated at startup relative to `canonical_workspace_root`. Rejects
absolute paths, `..`, paths that don't `starts_with` root. Directory must exist
(no silent creation).
_Avoid_: workdir jail, sandbox (reserved for v2 Sandbox enum)

## Example dialogue

> "How do I run a command with the exec component?"
> "First create a profile in your `[components.exec]` config — for example an `echo` profile
> with `executable = "echo"`, `args = { allow = "any" }`. Then use `exec:echo` in your route.
> Pass arguments via the `CamelExecArgs` header as a JSON array. The component handles
> spawning, timeout, and output capture — output comes back as JSON in the exchange body."
>
> "What happens if the command times out?"
> "The producer returns `Ok(exchange)` — not an error. The exchange body contains the
> partial output, headers include `CamelExecTimedOut: true` and `CamelExecExitAccepted: false`.
> Your route can inspect these in a `choice()` to branch on timeout vs success."
>
> "Can I run a shell command like `ls -la | grep foo`?"
> "No — the component uses execvp semantics (binary + literal argv). There is no shell
> interpretation. Pipe each command through separate profiles and compose with route EIPs,
> or use `allow_shell=true` to run a shell binary directly with explicit arguments."

## Log-level policy

| Site | Level | Rationale |
|------|-------|-----------|
| Producer denied by arg policy | `warn!` | Operator signal; route handler owns `error!` |
| Profile shell rejected | `warn!` | Operator misconfiguration (@audit) |
| Timeout fired | `warn!` | Operational signal, captured in headers |
| Non-zero exit (non-accepted) | `info!` | Normative; route branches on `CamelExecExitAccepted` |
| Non-zero exit (accepted) | `debug!` | Normative per profile config |
| Spawn failure | `error!` | System resource issue; no route handler running |
| Config validation error | `error!` | Startup, fatal |

## Breaking changes (0.x)

This is a new component introduced in 0.x — no breaking changes yet.
