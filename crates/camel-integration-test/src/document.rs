//! Scenario document model, parsing, and validation (ADR-0069 sections
//! 1-2).
//!
//! A scenario document is a `.test.yaml` (or `.test.yml`) sidecar that
//! declares one integration-tier test: exactly one route source
//! (`routeFiles`, `routeFilesFromRoot`, or inline `routes`), an ordered
//! `scenario:` action list, an optional document-level `finally:`
//! teardown list (prepare-class actions executed after the verdict),
//! an optional `env:` map with fixed fixture
//! values, an optional `envPassthrough:` allowlist, an optional
//! endpoint-keyed `partners:` scripting map, an optional pinned
//! `profile`, an optional document-level `sendDeadline` bounding
//! every send, an optional document-level `inbound:` listener
//! declaration (feature `http`), and an optional document-level
//! `logs:` assertion block (rc-tdgh5) whose grammar is clause-checked
//! here and evaluated against the harness capture window at run time.
//! Unknown fields are rejected.
//!
//! The scenario vocabulary and the unit-tier vocabulary (`inputs`,
//! `expects`, `intercepts`) never mix in one document. A document with
//! `scenario:` that also declares a unit-tier section is rejected at
//! load time.
//!
//! Durations (`sendDeadline`, `deadline`, `duration`,
//! `elapsedAtLeast`) are humantime strings, for example `"5s"` or
//! `"250ms"`, parsed during validation so errors can name the action
//! index.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use camel_api::Value;
use camel_core::RouteDefinition;
use noyalib::compat::serde_yaml;
use serde::Deserialize;

use crate::namespace::{NamespaceBinding, ReservedSource, validate_namespace_entries};
use error::{RawEndpointRef, classify_yaml_error, endpoint_from_raw, parse_duration};

// The partner-script grammar lives in its own module; the public
// types are re-exported here so the document API stays one surface.
pub use crate::partner_script::{PartnerFault, PartnerScript, PartnerScriptResponse, Times};
// The matcher algebra lives in the shared pure core (camel-matchers);
// re-exported here so the document API stays one surface. The raw
// serde stage below constructs these core types directly.
pub use camel_matchers::RequestExpectation as PartnerExpectation;
pub use camel_matchers::{CountBound, Expectation, PathFilter, RowsExpectation};
// The load-error vocabulary and the raw endpoint-reference
// conversion live in the submodule `error` (rc-0ahfl); `DocError`
// stays re-exported here so the document API keeps one surface.
pub mod error;
pub use error::DocError;
pub mod logs;
pub use logs::{LogLevel, LogsAssertion};
pub mod validate;
pub use validate::{ScenarioTarget, SqlTarget, SurrealTarget, ValidateExpectation};
// The `redis` validate-target grammar (redis-state-tier task 1): the
// target types and the load-time projection/ttl law.
pub mod redis_target;
pub use redis_target::{RedisTarget, RedisType};
use redis_target::{redis_expectation_from_value, redis_target_from_value};
use validate::{
    ABSENT_RESTRICTION, backticked, declares_absent, partner_expectation_from_value, reject_absent,
};
pub(crate) use validate::{
    expectation_from_value, sql_expectation_from_value, sql_query_lacks_order_by,
};

// ---------------------------------------------------------------------------
// Public model
// ---------------------------------------------------------------------------

/// A parsed scenario document. Route file paths stay as declared;
/// resolving them against the document directory or the project root is
/// the runner's job, the same split the unit-tier parser keeps.
#[derive(Debug)]
pub struct ScenarioDocument {
    /// The document's own path as parsed. The boot root may be a
    /// nearest-ancestor `Camel.toml` directory rather than the
    /// document's directory, so the document directory travels with
    /// the model: relative `routeFiles` anchor here (rc-jjzy5).
    pub source_path: std::path::PathBuf,
    /// The single declared route source.
    pub route_source: RouteSource,
    /// Ordered scenario actions.
    pub scenario: Vec<ScenarioAction>,
    /// Document-level teardown list (scenario-finally-hooks): actions
    /// executed after the verdict, regardless of the scenario outcome.
    /// The allowed set is prepare-class only: `sleep`, `sql`,
    /// `surreal`, `redis-del`, and `redis-unlink-prefix` (the
    /// `unlinkPrefix` form); `send`, `receive`, and `validate`
    /// are verdict actions and are rejected at load.
    /// Execution is the runner's post-verdict step (task 1.4). A
    /// declared list must be non-empty (the empty-`prepare` law).
    pub finally: Option<Vec<ScenarioAction>>,
    /// Document-level partner scripting, keyed by endpoint address.
    /// The grammar lives here; the runner consumes the map.
    pub partners: Option<BTreeMap<String, Vec<PartnerScript>>>,
    /// Fixed fixture values for the scenario; the layered environment
    /// source reads these before any ambient value.
    pub env: Option<BTreeMap<String, String>>,
    /// Ambient variable names allowed to pass through to the scenario.
    pub env_passthrough: Option<Vec<String>>,
    /// Profile pinned per document; an ambient profile would break
    /// hermeticity.
    pub profile: Option<String>,
    /// Document-level bound for every `send` action (rc-tr4w): an
    /// optional tighter deadline than the runner's thirty-second
    /// default, real time only (ADR-0069 §6).
    pub send_deadline: Option<Duration>,
    /// The document-level `inbound:` declaration (rc-5yon): the
    /// harness binds `127.0.0.1:0`, stages the listener on the HTTP
    /// component's global registry (ADR-0070), and exposes the bound
    /// address under the named bind variable so route URIs interpolate
    /// it. Provisioning runs behind the `http` feature; a declaration
    /// in a build without the feature is a named load error (ADR-0069
    /// §8 demand-gated activation).
    pub inbound: Option<InboundListener>,
    /// The document-level `logs:` assertion block (rc-tdgh5):
    /// optional; when present, the runner opens a capture window at
    /// document start and evaluates the clauses against the captured
    /// events after the action loop. Requires the harness's capture
    /// subscriber to own the process's tracing seat (first-wins
    /// `try_init` before the boot); otherwise the document fails
    /// through the apparatus class.
    pub logs: Option<LogsAssertion>,
    /// Declared `namespaces:` bindings, load-validated (bd rc-ql8eq):
    /// bindVar and base unique within the document, and the bindVar
    /// reserved against the document `env:` keys, the
    /// `envPassthrough` names, the partner bindVars, and the inbound
    /// bindVar.
    pub namespaces: Vec<NamespaceBinding>,
    /// Harness-minted namespace values, keyed by bindVar (bd rc-ql8eq).
    /// The parser NEVER reads this map from YAML: the harness writes
    /// it after parse, one mint per declared binding, from the
    /// invocation run id and the document ordinal. Empty by default,
    /// so a directly-constructed document resolves no namespace.
    pub minted_namespaces: BTreeMap<String, String>,
}

/// The route source of a scenario document. Exactly one form is
/// declared; the parser rejects zero or multiple declarations.
///
/// Not `Clone`: the inline form carries `RouteDefinition`s, which are
/// not `Clone`.
#[non_exhaustive]
pub enum RouteSource {
    /// Route files to load, relative to the document's directory.
    RouteFiles(Vec<PathBuf>),
    /// Route files to load, resolved against the nearest ancestor
    /// `Camel.toml` directory (the project root).
    RouteFilesFromRoot(Vec<PathBuf>),
    /// Inline route definitions, parsed at load time.
    Inline(Vec<RouteDefinition>),
}

impl std::fmt::Debug for RouteSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // `RouteDefinition` implements neither `Debug` nor `Clone`;
            // the inline form reports its route count only.
            Self::RouteFiles(files) => f.debug_tuple("RouteFiles").field(files).finish(),
            Self::RouteFilesFromRoot(files) => {
                f.debug_tuple("RouteFilesFromRoot").field(files).finish()
            }
            Self::Inline(routes) => f
                .debug_tuple("Inline")
                .field(&format_args!("{} route definitions", routes.len()))
                .finish(),
        }
    }
}

/// One ordered scenario action (ADR-0069 section 11, adopted from
/// Citrus: `send`, `receive` with a mandatory deadline, `sleep`,
/// `validate`, `sql`).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ScenarioAction {
    /// Send a message to an endpoint.
    Send {
        /// Target endpoint reference.
        to: EndpointRef,
        /// Message body; omitted means an empty body.
        body: Option<Value>,
        /// Message headers.
        headers: Option<BTreeMap<String, Value>>,
        /// Resolved method: explicit or inferred (`POST` with a body,
        /// `GET` without), uppercase.
        method: String,
        /// Reply assertion for `direct:` sends (rc-qvz6): the same
        /// matcher grammar `validate` parses, evaluated against the
        /// synchronous route reply the context-stimulus adapter
        /// returns. Load-time rejected on every other scheme.
        expect_reply: Option<Expectation>,
    },
    /// Receive a message from an endpoint before the deadline passes.
    Receive {
        /// Source endpoint reference.
        from: EndpointRef,
        /// Mandatory deadline, real monotonic time.
        deadline: Duration,
        /// Extractions into scenario variables, keyed by variable name.
        extract: Option<BTreeMap<String, String>>,
    },
    /// Pause the scenario for the given duration.
    Sleep {
        /// Sleep length.
        duration: Duration,
    },
    /// Assert an expectation against a scenario target.
    Validate {
        /// What to validate: the last message received on an endpoint,
        /// a scenario variable, a partner's recorded traffic, or a
        /// datasource read (sql or surreal).
        target: ScenarioTarget,
        /// Matcher expectation: the message grammar for `lastReceived`
        /// and `variable` targets, the partner count grammar for
        /// `partner` targets, the sql row grammar for `sql` and
        /// `surreal` targets.
        expectation: ValidateExpectation,
        /// Optional poll deadline. Only valid on `partner`, `sql`, and
        /// `surreal` targets, whose assertions settle asynchronously or
        /// read a live datasource; without it the partner assertion
        /// reads one immediate snapshot.
        deadline: Option<Duration>,
        /// Optional minimum wire-arrival age. Only valid on
        /// `lastReceived` targets: the last received message must have
        /// arrived at least this long after the scenario started (the
        /// not-before-X control `run.sh` expresses with `awk`). The
        /// assertion anchors to the message's wire arrival, never the
        /// consumption time.
        elapsed_at_least: Option<Duration>,
        /// Optional projection selector (`headers.<name>` or
        /// `body.<path>`) for absence assertions. Only valid on a
        /// `lastReceived` target paired with `Expectation::Absent`,
        /// whose none-projection proves the selected source absent.
        select: Option<String>,
    },
    /// Seed datasource state before the route assertions run (bd
    /// rc-25lup.1): execute the ordered `prepare` mutation statements
    /// against the named datasource's pool through the scenario `sql:`
    /// vocabulary. Reads are rejected at load (`is_read_statement`):
    /// the `validate` sql target owns reads, and the two vocabularies
    /// never mix. Activation is demand-gated behind the harness `sql`
    /// feature (the `inbound:`/`http` precedent, ADR-0069 §8); the
    /// grammar and validation run in every build.
    Sql {
        /// The datasource name as declared under `[datasources.*]` in
        /// `Camel.toml`.
        datasource: String,
        /// Ordered SQL mutation statements, executed in order against
        /// the datasource's pool.
        prepare: Vec<String>,
    },
    /// Seed datasource state before the route assertions run
    /// (surreal-state-tier task 1.1): execute the ordered `prepare`
    /// mutation statements against the named datasource through the
    /// scenario `surreal:` vocabulary. Reads are rejected at load
    /// (`is_surreal_read_statement`): the `validate` surreal target
    /// owns reads, and the two vocabularies never mix. Activation is
    /// demand-gated behind the harness `surreal` feature (the
    /// `sql:`/`http` precedent, ADR-0069 §8); the grammar and
    /// validation run in every build.
    Surreal {
        /// The datasource name as declared under `[datasources.*]` in
        /// `Camel.toml`.
        datasource: String,
        /// Ordered SurrealQL mutation statements, executed in order
        /// against the datasource.
        prepare: Vec<String>,
    },
    /// Delete-only redis prepare action (bd rc-6wodc): remove the
    /// declared literal keys through the named datasource in ONE
    /// `DEL`, before the route assertions run or in a document-level
    /// `finally:` list as teardown. Accepted in BOTH `scenario:` and
    /// `finally:` lists. Visibly distinct from the `validate` redis
    /// target (`datasource/key/type/ttl`, a read): the two
    /// vocabularies never mix, and `del` takes literal keys only —
    /// glob metacharacters are rejected at load, there is no
    /// `FLUSHDB`/`FLUSHALL`, no pattern delete, and no generic command
    /// runner. Activation is demand-gated behind the harness `redis`
    /// feature (the `sql:` precedent, ADR-0069 §8); the grammar and
    /// validation run in every build.
    RedisDel {
        /// The datasource name as declared under `[datasources.*]` in
        /// `Camel.toml`.
        datasource: String,
        /// Literal keys to delete; missing keys are success, never an
        /// error.
        keys: Vec<String>,
    },
    /// Namespace-scoped redis teardown (bd rc-ql8eq): `SCAN MATCH` the
    /// harness-minted namespace prefix and `UNLINK` every key under
    /// it. FINALLY-ONLY by law: a document-authored destructive scan
    /// must never run as a scenario prepare step, so the `scenario:`
    /// position rejects this variant at load. The template is
    /// `${env:BIND_VAR}SUFFIX`; `BIND_VAR` must name a declared
    /// `namespaces:` bindVar, and the runner resolves its value from
    /// the harness-minted map only (never the document `env:` map or
    /// the ambient environment). The suffix is literal and glob-free.
    /// Activation is demand-gated behind the harness `redis` feature
    /// (the `redis-del` precedent, ADR-0069 §8); the grammar and
    /// validation run in every build.
    RedisUnlinkPrefix {
        /// The datasource name as declared under `[datasources.*]` in
        /// `Camel.toml`.
        datasource: String,
        /// `${env:BIND_VAR}SUFFIX`; the NAME must be a declared
        /// namespace bindVar, the suffix a literal glob-free remainder.
        template: String,
    },
}

impl ScenarioAction {
    /// The `(bind variable, endpoint)` bindings this action's endpoint
    /// references declare.
    fn bindings(&self) -> Vec<(&str, &str)> {
        fn endpoint_bindings(endpoint: &EndpointRef) -> Vec<(&str, &str)> {
            endpoint.binding().into_iter().collect()
        }
        match self {
            Self::Send { to, .. } => endpoint_bindings(to),
            Self::Receive { from, .. } => endpoint_bindings(from),
            Self::Validate { target, .. } => match target {
                ScenarioTarget::LastReceived(endpoint) => endpoint_bindings(endpoint),
                // A partner target carrying `provisioning: harness`
                // declares a harness reference of its own: its `bindVar`
                // reserves the env key exactly like a send/receive
                // reference (rc-z1cjv). A plain-string target declares
                // nothing.
                ScenarioTarget::Partner(endpoint)
                    if endpoint.provisioning == Some(Provisioning::Harness) =>
                {
                    endpoint_bindings(endpoint)
                }
                ScenarioTarget::Partner(_) => Vec::new(),
                ScenarioTarget::Variable(_) => Vec::new(),
                // A sql target references a named datasource, never an
                // endpoint: it declares no bindings (the `Variable`
                // precedent).
                ScenarioTarget::Sql(_) => Vec::new(),
                // A surreal target references a named datasource, never
                // an endpoint: it declares no bindings (the sql
                // precedent).
                ScenarioTarget::Surreal(_) => Vec::new(),
                // A redis target references a named datasource, never
                // an endpoint: it declares no bindings (the sql
                // precedent).
                ScenarioTarget::Redis(_) => Vec::new(),
            },
            Self::Sleep { .. } => Vec::new(),
            // A `sql:` action references a named datasource, never an
            // endpoint: it declares no bindings.
            Self::Sql { .. } => Vec::new(),
            // A `surreal:` action references a named datasource, never
            // an endpoint: it declares no bindings.
            Self::Surreal { .. } => Vec::new(),
            // A `redis:` delete action references a named datasource,
            // never an endpoint: it declares no bindings.
            Self::RedisDel { .. } => Vec::new(),
            // A `redis:` unlink-prefix action references a named
            // datasource and a harness-minted namespace bindVar, never
            // an endpoint: it declares no bindings (the `RedisDel`
            // precedent).
            Self::RedisUnlinkPrefix { .. } => Vec::new(),
        }
    }
}

/// An endpoint reference: a bare endpoint string or a map with
/// `endpoint`, `provisioning`, and `bindVar` keys.
#[derive(Debug, Clone, PartialEq)]
pub struct EndpointRef {
    /// Endpoint URI, for example `http://127.0.0.1:9999/hook`.
    pub endpoint: String,
    /// Who owns the partner lifecycle; only `harness` is implemented in
    /// v1.
    pub provisioning: Option<Provisioning>,
    /// Scenario variable name the harness fills with this endpoint's
    /// bound address when provisioning is `harness`.
    pub bind_var: Option<String>,
}

impl EndpointRef {
    /// The `(bind variable, endpoint)` binding this reference declares,
    /// if any. The reserved env-key rule collects these pairs.
    fn binding(&self) -> Option<(&str, &str)> {
        self.bind_var
            .as_deref()
            .map(|bind_var| (bind_var, self.endpoint.as_str()))
    }
}

/// Partner provisioning source (ADR-0069 section 9). The axis is who
/// owns the lifecycle. `testcontainer` and `user-provided` are reserved
/// grammar values; the parser rejects them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Provisioning {
    /// The harness binds an in-process listener on `127.0.0.1:0`. The
    /// only source implemented in v1.
    Harness,
}

/// The document's `inbound:` declaration (rc-5yon): v1 grammar is a
/// single map `inbound: {bindVar: NAME}`. The harness provisions one
/// listener per document, binds `127.0.0.1:0`, stages it on the HTTP
/// component's global registry (ADR-0070 staged consumption), and
/// fills the bind variable with `http://<bound-address>` so route
/// consumer URIs interpolate the staged socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboundListener {
    /// Scenario variable name the harness fills with the staged
    /// listener's `http://<bound-address>` URL.
    pub bind_var: String,
}

/// The scripted responses a document's `partners:` entry maps to, for
/// one endpoint key. `None` when the document declares no entry for
/// the endpoint — the caller binds a permissive partner. `Some` maps
/// each script grammar entry to its wire form: absent `status`
/// defaults to 200, absent `times` to `Times::Finite(1)` (serve
/// once), absent headers to the empty map, and the body follows the
/// client send path's `value_to_wire` encoding (empty when absent);
/// `delay` and `fault` map through.
///
/// The canonical `PartnerScript` → wire-form mapping; the CLI driver
/// and library-level scenarios bind partners through this function so
/// the semantics live in exactly one place.
#[cfg(feature = "http")]
pub fn partner_scripts_for(
    doc: &ScenarioDocument,
    endpoint: &str,
) -> Option<Vec<crate::adapters::http::ScriptedResponse>> {
    use crate::adapters::http::ScriptedResponse;
    let scripts = doc.partners.as_ref()?.get(endpoint)?;
    Some(
        scripts
            .iter()
            .map(|script| {
                let (status, headers, body) = match script.response.as_ref() {
                    Some(response) => (
                        response.status.unwrap_or(200),
                        response.headers.clone().unwrap_or_default(),
                        response.body.as_ref().map_or_else(Vec::new, |value| {
                            crate::adapters::http::value_to_wire(value)
                        }),
                    ),
                    // Fault entries carry no response; the placeholder
                    // keeps the wire form — serve checks the fault
                    // first, so the placeholder never reaches the wire.
                    None => (200, BTreeMap::new(), Vec::new()),
                };
                ScriptedResponse {
                    method: script.method.clone(),
                    path: script.path.clone(),
                    times: script.times.unwrap_or(Times::Finite(1)),
                    delay: script.delay,
                    fault: script.fault.clone(),
                    status,
                    headers,
                    body,
                }
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Raw serde stage
// ---------------------------------------------------------------------------

/// Raw document form. Unit-tier sections are captured, not rejected at
/// the serde layer, so the mixing ban can name them. Scenario items
/// stay raw values: the single-key action dispatch runs during
/// validation so errors can name the action index.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawDocument {
    route_files: Option<Vec<String>>,
    route_files_from_root: Option<Vec<String>>,
    routes: Option<serde_yaml::Value>,
    scenario: Option<Vec<serde_yaml::Value>>,
    // Document-level teardown list: raw node; the grammar walk runs
    // during validation so every error names the `finally[i]`
    // position (the `inbound:`/`logs:` raw-node precedent).
    finally: Option<serde_yaml::Value>,
    env: Option<BTreeMap<String, String>>,
    env_passthrough: Option<Vec<String>>,
    profile: Option<String>,
    // Document-level partner scripting: the raw map stays
    // endpoint-keyed with raw sequence values; conversion runs during
    // validation so errors can name the entry key.
    partners: Option<BTreeMap<String, serde_yaml::Value>>,
    // Document-level send bound: raw humantime string; parsed during
    // validation so the error names the field.
    send_deadline: Option<String>,
    // Document-level inbound listener declaration: raw node; the
    // grammar walk runs during validation so unknown fields name
    // themselves in every build, and the `http` feature gate fires
    // after structure (ADR-0069 §8 demand-gated activation).
    inbound: Option<serde_yaml::Value>,
    // Document-level log assertions (rc-tdgh5): raw node; the clause
    // walk (keys, level set, regex compile) runs during validation so
    // every error names the offending clause.
    logs: Option<serde_yaml::Value>,
    // Document-level namespace declarations (bd rc-ql8eq): raw node;
    // the grammar walk extracts the `(bindVar, base)` pairs during
    // validation so every error names the entry (the `inbound:`/`logs:`
    // raw-node precedent).
    namespaces: Option<serde_yaml::Value>,
    // Unit-tier vocabulary, present only to detect and name the mixing
    // ban violation.
    inputs: Option<serde_yaml::Value>,
    expects: Option<serde_yaml::Value>,
    intercepts: Option<serde_yaml::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawSend {
    to: RawEndpointRef,
    body: Option<Value>,
    headers: Option<BTreeMap<String, Value>>,
    /// Raw `method` string; optional. Validation resolves it (explicit
    /// or inferred from body presence) so errors can name the action
    /// index.
    method: Option<String>,
    /// Raw `expectReply` node; optional, `direct:` sends only.
    /// Validation converts it through the same matcher grammar
    /// `validate` uses, and rejects it on every other scheme.
    expect_reply: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawReceive {
    from: RawEndpointRef,
    /// Raw humantime string; required by validation, not by serde, so
    /// the error can name the action index.
    deadline: Option<String>,
    extract: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawSleep {
    /// Raw humantime string.
    duration: String,
}

/// Raw sql validate-target payload: the object under the `sql` key.
/// Field names stay snake_case despite the `camelCase` rename (no
/// multi-word fields today) — the attribute is load-bearing for the
/// deny-unknown error and future fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawSqlTarget {
    datasource: String,
    query: String,
}

/// Raw surreal validate-target payload: the object under the `surreal`
/// key, parsed next to the sql twin (surreal-state-tier task 1.2).
/// Field names stay snake_case despite the `camelCase` rename (no
/// multi-word fields today) — the attribute is load-bearing for the
/// deny-unknown error and future fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawSurrealTarget {
    datasource: String,
    query: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawValidate {
    /// Raw `target` node; the single-key form (`lastReceived` /
    /// `variable` / `partner`) converts during validation.
    target: serde_yaml::Value,
    expectation: Value,
    /// Raw humantime string; partner, sql, and surreal targets only,
    /// parsed during validation so the error can name the action index.
    deadline: Option<String>,
    /// Raw humantime string; `lastReceived` targets only, parsed
    /// during validation so the error can name the action index.
    elapsed_at_least: Option<String>,
    /// Optional selector for absence assertions; `lastReceived`
    /// targets only, checked during validation so the error can name
    /// the action index.
    select: Option<String>,
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// The glob metacharacters rejected in `routeFiles` /
/// `routeFilesFromRoot` entries (rc-rbde1). Scenario route files are
/// a literal file list, but the boot's discovery delegation
/// glob-interprets its patterns, so any of these characters would be
/// silently reinterpreted. Braces are literal in the current `glob`
/// dialect but stay in the rejected set: dialect drift would turn
/// them active, and the entry remains a literal on every platform.
pub(crate) const GLOB_METACHARACTERS: [char; 6] = ['*', '?', '[', ']', '{', '}'];

/// The glob metacharacters `entry` contains, space-joined and
/// deduplicated in first-found order (`* ?` for `a*?b*`); `None`
/// when the entry is metacharacter-free. Shared by the load-time doc
/// gate and the boot's defense-in-depth rejection, so the two can
/// never drift apart.
pub(crate) fn glob_metacharacters_in(entry: &str) -> Option<String> {
    let mut found = String::new();
    for ch in entry.chars().filter(|c| GLOB_METACHARACTERS.contains(c)) {
        if !found.contains(ch) {
            if !found.is_empty() {
                found.push(' ');
            }
            found.push(ch);
        }
    }
    (!found.is_empty()).then_some(found)
}

/// Parses and validates a scenario document. Validation order:
/// (a) the path carries a reserved test-document suffix; (b) the text
/// deserializes; (c) a non-empty `scenario:` section exists; (d) no
/// unit-tier section coexists with it; (e) exactly one route source
/// is declared, it is not inline (`routes` cannot boot in v1, so
/// the defect fails at load instead of at boot), and file-form
/// entries carry no glob metacharacters (rc-rbde1: literal file
/// list, no escape syntax);
/// (f) each action converts (single-key dispatch, deadlines, durations,
/// endpoint provisioning, expectation grammar, the `direct:`-only
/// `expectReply` gate) with action-index errors; (f2) each optional
/// `finally:` entry converts through the same dispatcher and must be a
/// prepare-class action, with `finally`-position errors; (g) each `partners`
/// entry converts (script grammar, response status range) with
/// entry-key errors; (h) no `env` key collides with a declared
/// `bindVar`; (i) each `partner` validate target URI equals a harness
/// endpoint reference declared by the scenario's own `send`/`receive`
/// actions, or self-declares the reference: an object-form
/// `provisioning: harness` target whose `http` URI a `partners:` entry
/// names. The optional `inbound:` section converts
/// between (g) and (h): grammar in every build, activation
/// demand-gated behind `http` (ADR-0069 §8). (j) The optional
/// `logs:` block converts (clause grammar: contains markers,
/// load-compiled regex, the noLevelAbove level set) with
/// clause-naming load errors.
pub fn parse_scenario_document(path: &Path) -> Result<ScenarioDocument, DocError> {
    if !camel_dsl::discovery::is_test_document(path) {
        return Err(DocError::NotTestDocument {
            path: path.to_path_buf(),
        });
    }
    let text = std::fs::read_to_string(path).map_err(|source| DocError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let raw = serde_yaml::from_str::<RawDocument>(&text)
        .map_err(|e| classify_yaml_error(&e.to_string()))?;

    // Phase A (bd rc-ql8eq): extract the raw `(bindVar, base)` pairs
    // before anything else so the list is available to `build_action`
    // (the template NAME validation) and to the reverse
    // partner-vs-namespace walk below. Phase B validates and types them
    // after the scenario actions are built.
    let raw_namespaces = namespaces_from_raw(raw.namespaces)?;

    // (c) This parser accepts scenario documents only, and the
    // scenario list must be non-empty: an empty list would yield a
    // trivially-green FULL document with zero actions (mirrors the
    // unit tier's non-empty `expects` rule).
    let Some(raw_scenario) = raw.scenario else {
        return Err(DocError::MissingScenario);
    };
    if raw_scenario.is_empty() {
        return Err(DocError::Validation {
            index: 0,
            message: "`scenario` must declare at least one action".to_string(),
        });
    }
    // (d) Mixing ban (ADR-0069 section 2).
    let mut unit_tier: Vec<&str> = Vec::new();
    if raw.inputs.is_some() {
        unit_tier.push("inputs");
    }
    if raw.expects.is_some() {
        unit_tier.push("expects");
    }
    if raw.intercepts.is_some() {
        unit_tier.push("intercepts");
    }
    if !unit_tier.is_empty() {
        return Err(DocError::MixedVocabulary {
            found: backticked(&unit_tier),
        });
    }
    // (e) Exactly one route source, with the unit-tier messages.
    let mut present: Vec<&'static str> = Vec::new();
    if raw.route_files.is_some() {
        present.push("routeFiles");
    }
    if raw.route_files_from_root.is_some() {
        present.push("routeFilesFromRoot");
    }
    if raw.routes.is_some() {
        present.push("routes");
    }
    let route_source = match present.as_slice() {
        ["routeFiles"] => RouteSource::RouteFiles(
            raw.route_files
                .unwrap_or_default()
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        ),
        ["routeFilesFromRoot"] => RouteSource::RouteFilesFromRoot(
            raw.route_files_from_root
                .unwrap_or_default()
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        ),
        ["routes"] => {
            let value = raw.routes.unwrap_or(serde_yaml::Value::Null);
            RouteSource::Inline(parse_inline_routes(&value)?)
        }
        [] => return Err(DocError::RouteSourceMissing),
        _ => {
            return Err(DocError::RouteSourceConflict {
                present: backticked(&present),
            });
        }
    };
    // (e, rc-rbde1) File-form entries are literal file paths, not
    // glob patterns: the boot delegates loading to route discovery,
    // which glob-interprets its patterns, so a metacharacter entry
    // would be silently reinterpreted (a literal `route?.yaml` also
    // matches sibling `routeX.yaml`; a literal `route[abc].yaml`
    // matches nothing and contributes zero routes). Rejected at load;
    // there is no escape syntax — the boot keeps its own rejection as
    // defense-in-depth for directly-constructed documents.
    if let RouteSource::RouteFiles(files) | RouteSource::RouteFilesFromRoot(files) = &route_source {
        for file in files {
            if let Some(found) = glob_metacharacters_in(&file.display().to_string()) {
                return Err(DocError::RouteFilesGlobMetacharacters {
                    entry: file.display().to_string(),
                    found,
                });
            }
        }
    }
    // (e, rc-9dpx) Inline route sources cannot boot in v1; reject at
    // load, before partners bind, instead of failing the boot after
    // the composition root is up. The boot keeps its own rejection as
    // defense-in-depth.
    if matches!(route_source, RouteSource::Inline(_)) {
        return Err(DocError::InlineRoutesRejected);
    }
    // (f) Action conversion.
    let mut scenario = Vec::with_capacity(raw_scenario.len());
    for (index, item) in raw_scenario.into_iter().enumerate() {
        let action = build_action(item, index, &raw_namespaces)?;
        // Parse-order law for `unlinkPrefix` (bd rc-ql8eq): grammar runs
        // in `build_action`; the position check runs next, before the
        // redis demand gate (which `finally_from_raw` applies), so a
        // featureless build reports the finally-only defect rather than
        // the missing feature. This departs from the `del` precedent,
        // whose gate fires inside `build_action`.
        if matches!(action, ScenarioAction::RedisUnlinkPrefix { .. }) {
            return Err(DocError::Validation {
                index,
                message: format!(
                    "`unlinkPrefix` is a finally-only teardown action; it must not appear in \
                     the `scenario:` list (scenario position {index})"
                ),
            });
        }
        scenario.push(action);
    }
    // (f2) Document-level `finally:` teardown list: the same
    // converter runs in every build, then the allowed-set match
    // rejects verdict actions. Errors are re-positioned at
    // `finally[i]`.
    let finally = raw
        .finally
        .map(|value| finally_from_raw(value, &raw_namespaces))
        .transpose()?;
    // (g) Partner scripting: entries convert from the raw sequence
    // with the entry key named on every failure; an empty sequence is
    // a valid, inert entry. The grammar conversion lives in the
    // partner-script module.
    let partners = crate::partner_script::partners_from_raw(raw.partners)?;
    // (g2) Inbound listener declaration: the grammar walk runs in
    // every build so grammar errors read identically with and without
    // the `http` feature; the feature gate fires inside, after
    // structure (ADR-0069 §8).
    let inbound = raw.inbound.map(inbound_from_raw).transpose()?;
    // (h) Reserved env keys: the harness binding wins over document
    // fixtures — both the endpoints' bindVars and, since rc-5yon, the
    // inbound listener's bindVar.
    if let Some(env) = raw.env.as_ref() {
        if let Some(inbound) = inbound.as_ref()
            && env.contains_key(&inbound.bind_var)
        {
            return Err(DocError::ReservedEnvKey {
                key: inbound.bind_var.clone(),
                endpoint: "inbound".to_string(),
            });
        }
        for action in &scenario {
            for (bind_var, endpoint) in action.bindings() {
                if env.contains_key(bind_var) {
                    return Err(DocError::ReservedEnvKey {
                        key: bind_var.to_string(),
                        endpoint: endpoint.to_string(),
                    });
                }
            }
        }
    }
    // (h2) Reverse direction of the namespace reservation walk (bd
    // rc-ql8eq): a partner bindVar must not shadow a declared
    // namespace bindVar either. The raw pairs are available before
    // Phase B validates them, so this check keeps the existing
    // action-indexed error shape.
    for (index, action) in scenario.iter().enumerate() {
        for (bind_var, endpoint) in action.bindings() {
            if raw_namespaces
                .iter()
                .any(|(namespace_bind_var, _)| namespace_bind_var == bind_var)
            {
                return Err(DocError::Validation {
                    index,
                    message: format!(
                        "endpoint `{endpoint}` declares bindVar `{bind_var}`, which collides \
                         with a declared namespace bindVar"
                    ),
                });
            }
        }
    }
    // Phase B (bd rc-ql8eq): validate and type the raw namespace
    // entries against the full reservation list: document `env:` keys,
    // `envPassthrough` names, partner bindVars, and the inbound
    // bindVar. Errors name the entry index and field; the
    // `NamespacesValidation` variant renders the `namespaces[index]`
    // position.
    let mut reserved: Vec<(String, ReservedSource)> = Vec::new();
    if let Some(env) = raw.env.as_ref() {
        reserved.extend(env.keys().map(|key| (key.clone(), ReservedSource::EnvKey)));
    }
    if let Some(env_passthrough) = raw.env_passthrough.as_ref() {
        reserved.extend(
            env_passthrough
                .iter()
                .map(|name| (name.clone(), ReservedSource::EnvPassthrough)),
        );
    }
    for action in &scenario {
        for (bind_var, _) in action.bindings() {
            reserved.push((bind_var.to_string(), ReservedSource::PartnerBindVar));
        }
    }
    if let Some(inbound) = inbound.as_ref() {
        reserved.push((inbound.bind_var.clone(), ReservedSource::InboundBindVar));
    }
    let namespaces = validate_namespace_entries(&raw_namespaces, &reserved).map_err(|err| {
        DocError::NamespacesValidation {
            index: err.index,
            message: err.message,
        }
    })?;
    // (i) Partner-target cross-check: a `partner` validate target URI
    // must equal a harness endpoint reference declared by the
    // scenario's own `send`/`receive` actions (URI string equality),
    // or self-declare the reference: an object-form `provisioning:
    // harness` target whose `http` URI a `partners:` entry names. A
    // typo'd URI would otherwise assert against traffic nobody
    // records.
    let mut harness_uris: Vec<&str> = Vec::new();
    let mut self_declared: Vec<&str> = Vec::new();
    let mut partner_targets: Vec<(usize, &EndpointRef)> = Vec::new();
    for (index, action) in scenario.iter().enumerate() {
        match action {
            ScenarioAction::Send { to, .. } => {
                if to.provisioning == Some(Provisioning::Harness) {
                    harness_uris.push(to.endpoint.as_str());
                }
            }
            ScenarioAction::Receive { from, .. } => {
                if from.provisioning == Some(Provisioning::Harness) {
                    harness_uris.push(from.endpoint.as_str());
                }
            }
            ScenarioAction::Validate {
                target: ScenarioTarget::Partner(endpoint),
                ..
            } => {
                partner_targets.push((index, endpoint));
                // Self-declaration grammar: object form with
                // `provisioning: harness` (a bare string can carry no
                // provisioning), an `http` scheme, and a `partners:`
                // entry scripting the URI. A bare map `{endpoint: U}`
                // without `provisioning: harness` also declares
                // nothing: the object-form shape alone is not a
                // self-declaration — `provisioning: harness` is the
                // declaration act.
                if endpoint.provisioning == Some(Provisioning::Harness)
                    && ref_scheme(&endpoint.endpoint) == Some("http")
                    && partners
                        .as_ref()
                        .is_some_and(|map| map.contains_key(&endpoint.endpoint))
                {
                    self_declared.push(endpoint.endpoint.as_str());
                }
            }
            _ => {}
        }
    }
    for (index, endpoint) in partner_targets {
        let declared = harness_uris.contains(&endpoint.endpoint.as_str())
            || (endpoint.provisioning == Some(Provisioning::Harness)
                && self_declared.contains(&endpoint.endpoint.as_str()));
        if !declared {
            return Err(DocError::Validation {
                index,
                message: format!(
                    "validate `partner` target `{}` matches no harness partner: declare the URI through a `send`/`receive` reference with `provisioning: harness`, or self-declare it with an object-form target carrying `provisioning: harness` and a `partners:` entry naming the URI",
                    endpoint.endpoint
                ),
            });
        }
    }
    // Reverse cross-check (bd rc-ilqg, moved from the CLI driver so
    // library callers get the identical rejection): every `partners:`
    // key must equal a wired harness `http` endpoint reference —
    // declared by a `send`/`receive` with `provisioning: harness`, or
    // self-declared by an object-form partner target. A typo of a
    // real key (`:0/order` vs `:0/orders`) fails here, at load,
    // BEFORE any partner binds — never as a silent fall-through to
    // the permissive default. Section-level: index 0.
    if let Some(partners) = &partners {
        let declared = |key: &str| {
            (ref_scheme(key) == Some("http") && harness_uris.contains(&key))
                || self_declared.contains(&key)
        };
        if let Some(key) = partners.keys().find(|key| !declared(key)) {
            return Err(DocError::Validation {
                index: 0,
                message: format!(
                    "partners[{key}]: no wired harness `http` endpoint reference declares this key"
                ),
            });
        }
    }
    // Document-level send bound: optional; a present value goes
    // through the same humantime grammar as the action deadlines,
    // naming the field on failure (index 0 — the section, not an
    // action, failed).
    let send_deadline = raw
        .send_deadline
        .as_deref()
        .map(|raw_deadline| parse_duration(raw_deadline, 0, "sendDeadline"))
        .transpose()?;
    // (j) Document-level log assertions (rc-tdgh5): the clause walk
    // runs during validation so a malformed block is a load error
    // naming the offending clause.
    let logs = raw.logs.map(logs::logs_from_raw).transpose()?;
    Ok(ScenarioDocument {
        source_path: path.to_path_buf(),
        route_source,
        scenario,
        finally,
        partners,
        env: raw.env,
        env_passthrough: raw.env_passthrough,
        profile: raw.profile,
        send_deadline,
        inbound,
        logs,
        namespaces,
        minted_namespaces: BTreeMap::new(),
    })
}

/// Phase A of the `namespaces:` parse (bd rc-ql8eq): extract the raw
/// `(bindVar, base)` pairs from the section. The grammar is a list of
/// maps with exactly `bindVar` and `base`; unknown keys, non-map
/// entries, and a non-list section are rejected naming the entry (the
/// `NamespacesValidation` variant renders the `namespaces[index]`
/// prefix; the non-list section error uses index 0). Semantic
/// validation (grammar, uniqueness, reservations) is Phase B, after
/// the scenario actions are built.
fn namespaces_from_raw(
    value: Option<serde_yaml::Value>,
) -> Result<Vec<(String, String)>, DocError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let entry_error =
        |index: usize, message: String| DocError::NamespacesValidation { index, message };
    let serde_yaml::Value::Sequence(entries) = value else {
        return Err(entry_error(
            0,
            format!("`namespaces` must be a list of maps with `bindVar` and `base`, got {value:?}"),
        ));
    };
    let mut pairs = Vec::with_capacity(entries.len());
    for (index, item) in entries.into_iter().enumerate() {
        let serde_yaml::Value::Mapping(ref map) = item else {
            return Err(entry_error(
                index,
                format!("entry must be a map with `bindVar` and `base`, got {item:?}"),
            ));
        };
        let mut bind_var: Option<String> = None;
        let mut base: Option<String> = None;
        for (key, value) in map {
            match key.as_str() {
                "bindVar" => {
                    let text = value.as_str().ok_or_else(|| {
                        entry_error(index, format!("`bindVar` must be a string, got {value:?}"))
                    })?;
                    bind_var = Some(text.to_string());
                }
                "base" => {
                    let text = value.as_str().ok_or_else(|| {
                        entry_error(index, format!("`base` must be a string, got {value:?}"))
                    })?;
                    base = Some(text.to_string());
                }
                other => {
                    return Err(entry_error(
                        index,
                        format!("unknown field `{other}`; expected `bindVar` and `base`"),
                    ));
                }
            }
        }
        let bind_var =
            bind_var.ok_or_else(|| entry_error(index, "requires a `bindVar` key".to_string()))?;
        let base = base.ok_or_else(|| entry_error(index, "requires a `base` key".to_string()))?;
        pairs.push((bind_var, base));
    }
    Ok(pairs)
}

/// Converts the raw `inbound:` node. The v1 grammar is a single map
/// `inbound: {bindVar: NAME}`; unknown fields are rejected naming the
/// key, mirroring the partners-section strictness. Structure is
/// validated in every build so grammar errors read identically with
/// and without the `http` feature; only a structurally valid
/// declaration reaches the demand gate (ADR-0069 §8), which rejects it
/// naming the section and the feature when the harness is built
/// without `http`. Section-level errors use index 0 — the section, not
/// an action, failed (the `sendDeadline` precedent).
fn inbound_from_raw(value: serde_yaml::Value) -> Result<InboundListener, DocError> {
    let section_error = |message: String| DocError::Validation { index: 0, message };
    let serde_yaml::Value::Mapping(ref map) = value else {
        return Err(section_error(format!(
            "`inbound` must be a map with a `bindVar` key, got {value:?}"
        )));
    };
    let mut bind_var: Option<String> = None;
    for (key, value) in map {
        match key.as_str() {
            "bindVar" => {
                let text = value.as_str().ok_or_else(|| {
                    section_error(format!(
                        "`inbound`: `bindVar` must be a string, got {value:?}"
                    ))
                })?;
                bind_var = Some(text.to_string());
            }
            other => {
                return Err(section_error(format!(
                    "`inbound`: unknown field `{other}`; expected `bindVar`"
                )));
            }
        }
    }
    let bind_var =
        bind_var.ok_or_else(|| section_error("`inbound` requires a `bindVar` key".to_string()))?;
    // Demand-gated activation (ADR-0069 §8): the grammar parsed; the
    // activation needs the `http` feature, which provisions the
    // listener.
    #[cfg(not(feature = "http"))]
    {
        let _ = bind_var;
        Err(section_error(
            "`inbound` requires the `http` feature, which this harness build does \
             not enable: rebuild with `--features http` (demand-gated activation)"
                .to_string(),
        ))
    }
    #[cfg(feature = "http")]
    Ok(InboundListener { bind_var })
}

/// Converts a raw `sql:` action into the model, feature-split so the
/// arm type checks in both configurations (bd rc-25lup.1).
///
/// Validation (read/empty-prepare defects, naming the action and
/// statement index) runs in every build BEFORE the gate; only a
/// structurally valid action reaches the demand gate, which — without
/// the harness `sql` feature — rejects it naming the feature and the
/// rebuild instruction (the `inbound:`/`http` precedent, ADR-0069 §8).
#[cfg(feature = "sql")]
fn sql_action_from_raw(
    raw: crate::sql_action::RawSqlAction,
    index: usize,
) -> Result<ScenarioAction, DocError> {
    let validated = crate::sql_action::validate_sql_action(&raw, index)
        .map_err(|message| DocError::Validation { index, message })?;
    Ok(ScenarioAction::Sql {
        datasource: validated.datasource,
        prepare: validated.prepare,
    })
}

/// The feature-off twin: the same validation hook, then the named
/// demand-gate error instead of the action.
#[cfg(not(feature = "sql"))]
fn sql_action_from_raw(
    raw: crate::sql_action::RawSqlAction,
    index: usize,
) -> Result<ScenarioAction, DocError> {
    if let Err(message) = crate::sql_action::validate_sql_action(&raw, index) {
        return Err(DocError::Validation { index, message });
    }
    Err(DocError::Validation {
        index,
        message: "`sql` requires the `sql` feature, which this harness build does \
                  not enable: rebuild with `--features sql` (demand-gated activation)"
            .to_string(),
    })
}

/// Converts a raw `surreal:` action into the model, feature-split so
/// the arm type checks in both configurations (surreal-state-tier
/// task 1.1).
///
/// Validation (read/empty-prepare defects, naming the action and
/// statement index) runs in every build BEFORE the gate; only a
/// structurally valid action reaches the demand gate, which — without
/// the harness `surreal` feature — rejects it naming the feature and
/// the rebuild instruction (the `sql:` precedent, ADR-0069 §8).
#[cfg(feature = "surreal")]
fn surreal_action_from_raw(
    raw: crate::surreal_action::RawSurrealAction,
    index: usize,
) -> Result<ScenarioAction, DocError> {
    let validated = crate::surreal_action::validate_surreal_action(&raw, index)
        .map_err(|message| DocError::Validation { index, message })?;
    Ok(ScenarioAction::Surreal {
        datasource: validated.datasource,
        prepare: validated.prepare,
    })
}

/// The feature-off twin: the same validation hook, then the named
/// demand-gate error instead of the action.
#[cfg(not(feature = "surreal"))]
fn surreal_action_from_raw(
    raw: crate::surreal_action::RawSurrealAction,
    index: usize,
) -> Result<ScenarioAction, DocError> {
    if let Err(message) = crate::surreal_action::validate_surreal_action(&raw, index) {
        return Err(DocError::Validation { index, message });
    }
    Err(DocError::Validation {
        index,
        message: "`surreal` requires the `surreal` feature, which this harness build does \
                  not enable: rebuild with `--features surreal` (demand-gated activation)"
            .to_string(),
    })
}

/// Converts a raw `redis:` item into the model. The raw twin carries
/// BOTH action fields optionally (so an unlink-only item deserializes),
/// and [`crate::redis_action::validate_redis_action`] owns the one-of
/// rule plus the form grammar. Every grammar defect is reported in
/// every build, before any demand gate.
///
/// The `del` form keeps its historical gate placement: the feature
/// demand gate fires here, inside `build_action` (the `sql:`
/// precedent, ADR-0069 §8). The `unlinkPrefix` form deliberately
/// departs: `build_action` stays position-agnostic and returns the
/// variant ungated, so the `scenario:` position check (which must
/// reject it as finally-only) precedes the gate. `finally_from_raw`
/// applies the gate after accepting the position — the parse-order law
/// is grammar -> position -> demand gate.
fn redis_action_from_raw(
    raw: crate::redis_action::RawRedisDelAction,
    index: usize,
    namespace_bind_vars: &[(String, String)],
) -> Result<ScenarioAction, DocError> {
    let declared_bind_vars: Vec<String> = namespace_bind_vars
        .iter()
        .map(|(bind_var, _base)| bind_var.clone())
        .collect();
    match crate::redis_action::validate_redis_action(&raw, &declared_bind_vars, index) {
        Ok(crate::redis_action::ValidatedRedisAction::Del(validated)) => {
            redis_del_action_from_validated(validated, index)
        }
        Ok(crate::redis_action::ValidatedRedisAction::UnlinkPrefix(validated)) => {
            Ok(ScenarioAction::RedisUnlinkPrefix {
                datasource: validated.datasource,
                template: validated.template,
            })
        }
        Err(message) => Err(DocError::Validation { index, message }),
    }
}

/// Applies the demand gate to a validated `del` action (feature-on
/// half of the split).
#[cfg(feature = "redis")]
fn redis_del_action_from_validated(
    validated: crate::redis_action::RedisDelAction,
    _index: usize,
) -> Result<ScenarioAction, DocError> {
    Ok(ScenarioAction::RedisDel {
        datasource: validated.datasource,
        keys: validated.keys,
    })
}

/// The feature-off twin: the grammar already passed, so only the named
/// demand-gate error remains.
#[cfg(not(feature = "redis"))]
fn redis_del_action_from_validated(
    _validated: crate::redis_action::RedisDelAction,
    index: usize,
) -> Result<ScenarioAction, DocError> {
    Err(DocError::Validation {
        index,
        message: "the `redis` action requires the `redis` feature, which this harness build \
                  does not enable: rebuild with `--features redis` (demand-gated activation)"
            .to_string(),
    })
}

/// Parses inline `routes` through the shared DSL parser. `parse_yaml`
/// expects a top-level `routes:` key; the inline value (the array under
/// `routes:`) is wrapped back into that shape, the same as the unit-tier
/// runner.
fn parse_inline_routes(value: &serde_yaml::Value) -> Result<Vec<RouteDefinition>, DocError> {
    let mut mapping = serde_yaml::Mapping::new();
    mapping.insert("routes", value.clone());
    let text = serde_yaml::to_string(&serde_yaml::Value::Mapping(mapping))
        .map_err(|e| DocError::InlineRoutes(format!("failed to serialize inline routes: {e}")))?;
    camel_dsl::parse_yaml(&text).map_err(|e| DocError::InlineRoutes(e.to_string()))
}

/// Converts the raw document-level `finally:` node into the ordered
/// teardown list. A declared list must be non-empty (the
/// empty-`prepare` law). Entries dispatch through [`build_action`] so
/// the grammar walk and the feature demand gate run in every build;
/// every resulting error is re-positioned through
/// [`DocError::FinallyValidation`] so the rendered index reads
/// `finally[i]` rather than the `scenario[i]` the `Validation` variant
/// hardcodes. The parsed variant must be prepare-class: `sleep`,
/// `sql`, `surreal`, `redis-del`, or `redis-unlink-prefix`. Verdict
/// actions (`send`, `receive`, `validate`) are rejected at load.
///
/// The `unlinkPrefix` demand gate fires HERE, after the finally
/// position accepted the variant: the `scenario:` loop rejects the
/// position first, so the parse order is grammar -> position -> gate.
fn finally_from_raw(
    value: serde_yaml::Value,
    namespace_bind_vars: &[(String, String)],
) -> Result<Vec<ScenarioAction>, DocError> {
    let serde_yaml::Value::Sequence(entries) = value else {
        return Err(DocError::FinallyValidation {
            index: 0,
            message: format!("`finally` must be a list of actions, got {value:?}"),
        });
    };
    if entries.is_empty() {
        return Err(DocError::FinallyValidation {
            index: 0,
            message: "`finally` must declare at least one action".to_string(),
        });
    }
    let mut actions = Vec::with_capacity(entries.len());
    for (index, item) in entries.into_iter().enumerate() {
        let action = build_action(item, index, namespace_bind_vars)
            .map_err(|error| finally_position_error(index, error))?;
        match &action {
            ScenarioAction::Sleep { .. }
            | ScenarioAction::Sql { .. }
            | ScenarioAction::Surreal { .. }
            | ScenarioAction::RedisDel { .. }
            | ScenarioAction::RedisUnlinkPrefix { .. } => {}
            ScenarioAction::Send { .. } => return Err(finally_verdict_error(index, "send")),
            ScenarioAction::Receive { .. } => return Err(finally_verdict_error(index, "receive")),
            ScenarioAction::Validate { .. } => {
                return Err(finally_verdict_error(index, "validate"));
            }
        }
        // The unlink-prefix demand gate: `build_action` deliberately
        // left the variant ungated so the scenario position check could
        // precede it. The finally position is the accepted one, so the
        // gate fires now (featureless builds only).
        #[cfg(not(feature = "redis"))]
        if matches!(&action, ScenarioAction::RedisUnlinkPrefix { .. }) {
            return Err(DocError::FinallyValidation {
                index,
                message: "the `redis` `unlinkPrefix` action requires the `redis` feature, which \
                          this harness build does not enable: rebuild with `--features redis` \
                          (demand-gated activation)"
                    .to_string(),
            });
        }
        actions.push(action);
    }
    Ok(actions)
}

/// Re-positions a [`build_action`] failure at the `finally:` index.
/// The inner message is preserved: grammar and demand-gate text read
/// exactly as they do for a scenario action. Message-carrying
/// structured variants are unwrapped to their bare message, and the
/// variant that embeds a `scenario[i]` position is re-rendered without
/// it, so a teardown error never claims a scenario position and never
/// doubles the `doc-validation:` token.
fn finally_position_error(index: usize, error: DocError) -> DocError {
    let message = match error {
        DocError::Validation { message, .. } | DocError::Partners { message, .. } => message,
        DocError::ExpectReplyOnUnsupportedSend { scheme, .. } => {
            format!("`expectReply` is only valid on a `direct:` send, not `{scheme}` (exit 2)")
        }
        other => other
            .to_string()
            .trim_start_matches("doc-validation: ")
            .to_string(),
    };
    DocError::FinallyValidation { index, message }
}

/// The allowed-set rejection for a verdict action declared in
/// `finally:`, naming the action key and the accepted prepare-class
/// set.
fn finally_verdict_error(index: usize, action: &str) -> DocError {
    DocError::FinallyValidation {
        index,
        message: format!(
            "`{action}` is a verdict action; `finally:` accepts only prepare-class actions: \
             sleep, sql, surreal, redis-del, redis-unlink-prefix"
        ),
    }
}

/// Converts one raw action item into the public model. An item is a
/// single-key map (`send`, `receive`, `sleep`, `validate`, `sql`,
/// `surreal`, `redis`); dispatch
/// runs here, not in serde, so every failure carries the action index.
/// `namespace_bind_vars` is the document's Phase A `(bindVar, base)`
/// list, threaded so the `unlinkPrefix` template NAME validation can
/// run against it at build time.
fn build_action(
    item: serde_yaml::Value,
    index: usize,
    namespace_bind_vars: &[(String, String)],
) -> Result<ScenarioAction, DocError> {
    let action_error = |message: String| DocError::Validation { index, message };
    let serde_yaml::Value::Mapping(ref map) = item else {
        return Err(action_error(format!(
            "action must be a single-key map (`send`, `receive`, `sleep`, `validate`, `sql`, \
             `surreal`, `redis`), got {item:?}"
        )));
    };
    let Some((key, content)) = map.iter().next() else {
        return Err(action_error(
            "action must be a single-key map (`send`, `receive`, `sleep`, `validate`, `sql`, \
             `surreal`, `redis`), got an empty map"
                .to_string(),
        ));
    };
    if map.len() != 1 {
        return Err(action_error(format!(
            "action must declare exactly one key, got {}",
            backticked(&map.keys().map(String::as_str).collect::<Vec<_>>())
        )));
    }
    let action_error_from_serde = |e: serde_yaml::Error| action_error(e.to_string());
    match key.as_str() {
        "send" => {
            let raw: RawSend =
                serde_yaml::from_value(content.clone()).map_err(action_error_from_serde)?;
            let method = match raw.method {
                Some(method) => {
                    let upper = method.trim().to_ascii_uppercase();
                    if !is_http_token(&upper) {
                        return Err(action_error(format!(
                            "send action `method` must be a valid HTTP method name, got `{method}`"
                        )));
                    }
                    upper
                }
                None => {
                    if raw.body.is_some() {
                        "POST".to_string()
                    } else {
                        "GET".to_string()
                    }
                }
            };
            // (rc-qvz6) `expectReply` reads the synchronous reply only
            // the context-stimulus `direct:` send produces; partner
            // sends park their roundtrips for a later `receive` and
            // fake adapters record sends without answering, so the
            // assertion is rejected at load on every other scheme.
            let scheme = ref_scheme(&raw.to.endpoint);
            if raw.expect_reply.is_some() && scheme != Some("direct") {
                return Err(DocError::ExpectReplyOnUnsupportedSend {
                    index,
                    // A scheme-less reference names no scheme to
                    // render; the explicit phrase keeps the
                    // diagnostic from degrading to an empty name.
                    scheme: scheme.unwrap_or("no scheme").to_string(),
                });
            }
            let expect_reply = raw
                .expect_reply
                .map(|value| expectation_from_value(&value, index, "expectReply"))
                .transpose()?;
            if let Some(expectation) = &expect_reply {
                reject_absent(expectation, index, Some("expectReply"))?;
            }
            Ok(ScenarioAction::Send {
                to: endpoint_from_raw(raw.to)?,
                body: raw.body,
                headers: raw.headers,
                method,
                expect_reply,
            })
        }
        "receive" => {
            let raw: RawReceive =
                serde_yaml::from_value(content.clone()).map_err(action_error_from_serde)?;
            let deadline = raw.deadline.ok_or_else(|| {
                action_error(
                    "receive action requires a `deadline` (humantime string, e.g. `5s`)"
                        .to_string(),
                )
            })?;
            Ok(ScenarioAction::Receive {
                from: endpoint_from_raw(raw.from)?,
                deadline: parse_duration(&deadline, index, "deadline")?,
                extract: raw.extract,
            })
        }
        "sleep" => {
            let raw: RawSleep =
                serde_yaml::from_value(content.clone()).map_err(action_error_from_serde)?;
            Ok(ScenarioAction::Sleep {
                duration: parse_duration(&raw.duration, index, "sleep duration")?,
            })
        }
        "validate" => {
            let raw: RawValidate =
                serde_yaml::from_value(content.clone()).map_err(action_error_from_serde)?;
            let target = build_target(&raw.target, index)?;
            let deadline = match raw.deadline.as_deref() {
                None => None,
                // The poll deadline exists because a partner count
                // settles asynchronously and a sql or surreal read runs
                // against a live datasource; on any other target it has
                // no meaning and is a grammar error.
                Some(raw_deadline)
                    if matches!(
                        target,
                        ScenarioTarget::Partner(_)
                            | ScenarioTarget::Sql(_)
                            | ScenarioTarget::Surreal(_)
                            | ScenarioTarget::Redis(_)
                    ) =>
                {
                    Some(parse_duration(raw_deadline, index, "deadline")?)
                }
                Some(raw_deadline) => {
                    return Err(action_error(format!(
                        "`deadline` is only valid on a `partner`, `sql`, or `surreal`, or a `redis` validate target, got `{raw_deadline}`"
                    )));
                }
            };
            let elapsed_at_least = match raw.elapsed_at_least.as_deref() {
                None => None,
                // The elapsed bound measures the wire arrival of the
                // last received message against the scenario start;
                // only that target carries an arrival to measure.
                Some(raw_bound) if matches!(target, ScenarioTarget::LastReceived(_)) => {
                    Some(parse_duration(raw_bound, index, "elapsedAtLeast")?)
                }
                Some(raw_bound) => {
                    return Err(action_error(format!(
                        "`elapsedAtLeast` is only valid on a `lastReceived` validate target, got `{raw_bound}`"
                    )));
                }
            };
            // Absence is a path-scoped projection on the last received
            // message: on any other target `absent` and `select`
            // declare nothing. The `absent` pre-check runs before the
            // target-specific grammar so every non-`lastReceived`
            // target reports the same absence-specific diagnostic.
            if declares_absent(&raw.expectation)
                && !matches!(target, ScenarioTarget::LastReceived(_))
            {
                return Err(action_error(ABSENT_RESTRICTION.to_string()));
            }
            if let Some(selector) = raw.select.as_deref()
                && !matches!(target, ScenarioTarget::LastReceived(_))
            {
                return Err(action_error(format!(
                    "`select` is only valid on a `lastReceived` validate target, got `{selector}`"
                )));
            }
            let expectation = match &target {
                ScenarioTarget::Partner(_) => ValidateExpectation::Partner(
                    partner_expectation_from_value(&raw.expectation, index)?,
                ),
                ScenarioTarget::Sql(_) => {
                    ValidateExpectation::Rows(sql_expectation_from_value(&raw.expectation, index)?)
                }
                ScenarioTarget::Surreal(_) => {
                    let rows = sql_expectation_from_value(&raw.expectation, index)?;
                    // Surreal-specific deviation (surreal-state-tier
                    // task 1.2): the driver returns key-sorted objects,
                    // so the projection order is not recoverable —
                    // row patterns cannot align to a query's implicit
                    // projection and `rows` requires `columns`. Count
                    // bounds assert the row count and need no order.
                    if rows.rows.is_some() && rows.columns.is_none() {
                        return Err(action_error(
                            "surreal expectation: `rows` requires `columns`; the surreal \
                             driver returns key-sorted objects and the projection order is not \
                             recoverable"
                                .to_string(),
                        ));
                    }
                    ValidateExpectation::Rows(rows)
                }
                ScenarioTarget::Redis(target) => ValidateExpectation::Rows(
                    redis_expectation_from_value(&raw.expectation, index, target.r#type.schema())?,
                ),
                _ => ValidateExpectation::Message(expectation_from_value(
                    &raw.expectation,
                    index,
                    "expectation",
                )?),
            };
            // `select` exists solely for absence assertions in v1: the
            // projection proves a header or body path absent, and every
            // other pairing already has a matcher that expresses it.
            let absent = matches!(
                expectation,
                ValidateExpectation::Message(Expectation::Absent)
            );
            if let Some(selector) = raw.select.as_deref()
                && !absent
            {
                return Err(action_error(format!(
                    "`select` exists solely for absence assertions; pair it with `expectation: {{absent: null}}`, got `{selector}`"
                )));
            }
            if absent && !matches!(target, ScenarioTarget::LastReceived(_)) {
                return Err(action_error(ABSENT_RESTRICTION.to_string()));
            }
            if absent && raw.select.is_none() {
                return Err(action_error(
                    "`absent` requires `select` naming the header or body path to prove absent"
                        .to_string(),
                ));
            }
            if let Some(selector) = raw.select.as_deref() {
                // Bare `body`/`headers` and every scalar head always
                // resolve to a value (absent scalars already map to
                // null), so only a non-empty sub-path can produce the
                // none-projection absence needs.
                let provable = selector.split_once('.').is_some_and(|(head, rest)| {
                    matches!(head, "headers" | "body") && !rest.is_empty()
                });
                if !provable {
                    return Err(action_error(format!(
                        "`select` head must be `headers.<name>` or `body.<path>`; `{selector}` cannot prove absence (bare and scalar heads always resolve)"
                    )));
                }
            }
            // Nondeterminism advisory (bd rc-25lup.2): an ordered
            // `rows` assertion over a query without `ORDER BY` depends
            // on the database's row return order. Advisory only — the
            // grammar accepts the document; the warning names the
            // action index so a big scenario stays triageable. The
            // surreal target carries the same rule (surreal-state-tier
            // task 1.2); one shared warn callsite keeps the callsite
            // interest cache single-seated (bd rc-img5).
            let advisory = match (&target, &expectation) {
                (ScenarioTarget::Sql(target), ValidateExpectation::Rows(rows)) => {
                    Some(("sql", target.query.as_str(), rows))
                }
                (ScenarioTarget::Surreal(target), ValidateExpectation::Rows(rows)) => {
                    Some(("surreal", target.query.as_str(), rows))
                }
                _ => None,
            };
            if let Some((flavor, query, rows)) = advisory
                && !rows.unordered
                && rows.rows.is_some()
                && sql_query_lacks_order_by(query)
            {
                tracing::warn!(
                    "validate action {index}: {flavor} query has no `ORDER BY`; the ordered \
                     `rows` assertion is nondeterministic without it — declare `unordered: \
                     true` or add `ORDER BY`"
                );
            }
            Ok(ScenarioAction::Validate {
                target,
                expectation,
                deadline,
                elapsed_at_least,
                select: raw.select,
            })
        }
        crate::sql_action::SQL_ACTION_KEY => {
            let raw: crate::sql_action::RawSqlAction =
                serde_yaml::from_value(content.clone()).map_err(action_error_from_serde)?;
            // Ordering mandate (bd rc-25lup.1): validation runs BEFORE
            // the feature demand gate, so a read or an empty prepare
            // list fails doc-validation naming the action index and the
            // statement index in BOTH feature configurations — the
            // document defect is independent of what this build can
            // execute (the inbound grammar precedent).
            sql_action_from_raw(raw, index)
        }
        crate::surreal_action::SURREAL_ACTION_KEY => {
            let raw: crate::surreal_action::RawSurrealAction =
                serde_yaml::from_value(content.clone()).map_err(action_error_from_serde)?;
            // Ordering mandate (the `sql:` precedent): validation runs
            // BEFORE the feature demand gate, so a read or an empty
            // prepare list fails doc-validation naming the action
            // index and the statement index in BOTH feature
            // configurations — the document defect is independent of
            // what this build can execute.
            surreal_action_from_raw(raw, index)
        }
        crate::redis_action::REDIS_DEL_ACTION_KEY => {
            let raw: crate::redis_action::RawRedisDelAction =
                serde_yaml::from_value(content.clone()).map_err(action_error_from_serde)?;
            // Ordering mandate (bd rc-ql8eq): the one-of rule and the
            // template grammar run in every build BEFORE the demand
            // gate. The `del` gate stays inside this call (the `sql:`
            // precedent); the `unlinkPrefix` gate fires later, in
            // `finally_from_raw`, after the position check.
            redis_action_from_raw(raw, index, namespace_bind_vars)
        }
        other => Err(action_error(format!(
            "unknown action `{other}`; expected `send`, `receive`, `sleep`, `validate`, `sql`, \
             `surreal`, or `redis`"
        ))),
    }
}

/// Builds a `validate` target from the raw `target` node: a single-key
/// map (`lastReceived`, `variable`, `partner`, `sql`, `surreal`, or
/// `redis`).
fn build_target(value: &serde_yaml::Value, index: usize) -> Result<ScenarioTarget, DocError> {
    let action_error = |message: String| DocError::Validation { index, message };
    let serde_yaml::Value::Mapping(map) = value else {
        return Err(action_error(format!(
            "validate `target` must be a single-key map (`lastReceived`, `variable`, `partner`, `sql`, `surreal`, or `redis`), got {value:?}"
        )));
    };
    let Some((key, content)) = map.iter().next() else {
        return Err(action_error(
            "validate `target` must be a single-key map (`lastReceived`, `variable`, `partner`, `sql`, `surreal`, or `redis`), got an empty map"
                .to_string(),
        ));
    };
    match key.as_str() {
        "lastReceived" => {
            let raw: RawEndpointRef =
                serde_yaml::from_value(content.clone()).map_err(|e| action_error(e.to_string()))?;
            Ok(ScenarioTarget::LastReceived(endpoint_from_raw(raw)?))
        }
        "variable" => match content.as_str() {
            Some(name) => Ok(ScenarioTarget::Variable(name.to_string())),
            None => Err(action_error(format!(
                "validate `variable` target must be a string, got {content:?}"
            ))),
        },
        "partner" => {
            let raw: RawEndpointRef =
                serde_yaml::from_value(content.clone()).map_err(|e| action_error(e.to_string()))?;
            Ok(ScenarioTarget::Partner(endpoint_from_raw(raw)?))
        }
        "sql" => {
            let raw: RawSqlTarget =
                serde_yaml::from_value(content.clone()).map_err(|e| action_error(e.to_string()))?;
            if raw.datasource.is_empty() {
                return Err(action_error(
                    "validate `sql` target requires a non-empty `datasource`".to_string(),
                ));
            }
            if raw.query.is_empty() {
                return Err(action_error(
                    "validate `sql` target requires a non-empty `query`".to_string(),
                ));
            }
            // Vocabulary split (bd rc-25lup.1): the validate sql target
            // owns reads only; the `sql:` prepare action owns
            // mutations. Mirrors the prepare-side rejection phrasing.
            if !crate::sql_action::is_read_statement(&raw.query) {
                return Err(action_error(
                    "validate `sql` target: query is not a read (select/with prefix); reads \
                     belong to the validate sql target, the `sql:` prepare action owns mutations"
                        .to_string(),
                ));
            }
            Ok(ScenarioTarget::Sql(SqlTarget {
                datasource: raw.datasource,
                query: raw.query,
            }))
        }
        "surreal" => {
            let raw: RawSurrealTarget =
                serde_yaml::from_value(content.clone()).map_err(|e| action_error(e.to_string()))?;
            if raw.datasource.is_empty() {
                return Err(action_error(
                    "validate `surreal` target requires a non-empty `datasource`".to_string(),
                ));
            }
            if raw.query.is_empty() {
                return Err(action_error(
                    "validate `surreal` target requires a non-empty `query`".to_string(),
                ));
            }
            // Vocabulary split (the `sql` target law): the validate
            // surreal target owns reads only; the `surreal:` prepare
            // action owns mutations. Mirrors the prepare-side rejection
            // phrasing.
            if !crate::surreal_action::is_surreal_read_statement(&raw.query) {
                return Err(action_error(
                    "validate `surreal` target: query is not a read (select prefix); reads \
                     belong to the validate surreal target, the `surreal:` prepare action owns \
                     mutations"
                        .to_string(),
                ));
            }
            // Single-statement law: a `;` separator followed by further
            // non-whitespace text appends a statement. The validate
            // target asserts against one read; appended statements are
            // the `surreal:` prepare action's vocabulary. A trailing
            // `;` with nothing after it is tolerated.
            if let Some((_, rest)) = raw.query.split_once(';')
                && !rest.trim().is_empty()
            {
                return Err(action_error(
                    "validate `surreal` target: query must be a single statement; text after \
                     `;` appends statements, which the validate target rejects"
                        .to_string(),
                ));
            }
            Ok(ScenarioTarget::Surreal(SurrealTarget {
                datasource: raw.datasource,
                query: raw.query,
            }))
        }
        "redis" => Ok(ScenarioTarget::Redis(redis_target_from_value(
            content, index,
        )?)),
        other => Err(action_error(format!(
            "unknown validate target `{other}`; expected `lastReceived`, `variable`, `partner`, `sql`, `surreal`, or `redis`"
        ))),
    }
}

/// The scheme prefix of an endpoint URI: the non-empty text before
/// the first `:`, or `None` when the URI carries no scheme — which
/// requires the separator; a colon-less string (`orders`) is a bare
/// name, not a scheme.
fn ref_scheme(endpoint: &str) -> Option<&str> {
    let (scheme, _) = endpoint.split_once(':')?;
    (!scheme.is_empty()).then_some(scheme)
}

/// Whether `s` is a valid HTTP token: non-empty and composed only of
/// ASCII alphanumerics or one of ``!#$%&'*+-.^_`|~``. Crate-visible
/// for the parse-test module.
pub(crate) fn is_http_token(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '!' | '#'
                        | '$'
                        | '%'
                        | '&'
                        | '\''
                        | '*'
                        | '+'
                        | '-'
                        | '.'
                        | '^'
                        | '_'
                        | '`'
                        | '|'
                        | '~'
                )
        })
}
