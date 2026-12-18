//! Scenario-document execution (ADR-0069 sections 4, 5, 7, 10).
//!
//! Path selection lives in [`run_scenario_doc`]: a document whose wire
//! schemes this build provisions beyond `fake` — or that carries a
//! `sql:` action this build executes (bd rc-25lup.1), or a `surreal:`
//! action / surreal validate target this build executes
//! (surreal-state-tier) — runs through the embedded full boot
//! (`integration-http`: harness `http` partners and `direct` route
//! stimulus; `integration-sql`: the `sql:` datasource action;
//! `integration-surreal`: the `surreal:` datasource action and the
//! surreal validate target); a `fake`-only document keeps the no-boot
//! smoke path; any other scheme reports `infra-unavailable` naming the
//! adapter. Both
//! paths execute the ORIGINAL document through `run_scenario_document`
//! and map the per-action outcome to rows through [`outcome_rows`];
//! the taxonomy exit mapping (verdict 1, apparatus 2, doc-validation
//! 2) lives in the caller.

use std::path::Path;

use super::runner::EndpointResult;

/// The endpoint scheme the no-boot smoke path binds an in-memory
/// [`FakeAdapter`] for; the only partner scheme every build provides.
const FAKE_SCHEME: &str = "fake";

/// The wire schemes the full-boot path provisions when the CLI is built
/// with `integration-http` (ADR-0069 section 8): `direct` rides the
/// booted context's producer path, `http` binds a harness partner. A
/// `fake`-only document never boots — it stays on the smoke path.
#[cfg(feature = "integration-http")]
const BOOT_SCHEMES: [&str; 3] = [FAKE_SCHEME, "direct", "http"];

/// The wire schemes the full-boot path provisions in an sql-only build
/// (`integration-sql` without `integration-http`): no `http` partner,
/// so an `http` endpoint falls back to the smoke path's
/// `infra-unavailable` instead of a runtime failure.
#[cfg(all(not(feature = "integration-http"), feature = "integration-sql"))]
const BOOT_SCHEMES: [&str; 2] = [FAKE_SCHEME, "direct"];

/// The wire schemes the full-boot path provisions in a surreal-only
/// build (`integration-surreal` without `integration-http` or
/// `integration-sql`): the same `direct` stimulus and no `http`
/// partner — surreal actions and validate targets reference a named
/// datasource, never a wire endpoint.
#[cfg(all(
    not(feature = "integration-http"),
    not(feature = "integration-sql"),
    feature = "integration-surreal"
))]
const BOOT_SCHEMES: [&str; 2] = [FAKE_SCHEME, "direct"];

/// What this build's smoke path can provide, for the
/// infra-unavailable message. Without `integration-http` the string is
/// the historical one verbatim; `integration-sql` adds the `sql:`
/// action it executes; `integration-surreal` adds the `surreal:`
/// datasource action and the surreal validate target.
fn provided_adapters() -> String {
    let fragments = [
        "the `fake:` in-memory adapter",
        #[cfg(feature = "integration-http")]
        "the `http:` wire partner",
        #[cfg(feature = "integration-sql")]
        "the `sql:` datasource action",
        #[cfg(feature = "integration-surreal")]
        "the `surreal:` datasource action and surreal validate target",
        #[cfg(feature = "integration-redis")]
        "the redis validate target",
    ];
    if fragments.len() == 1 {
        format!("only {}", fragments[0])
    } else {
        fragments.join(", ")
    }
}

#[cfg(all(
    not(feature = "integration-http"),
    not(feature = "integration-sql"),
    not(feature = "integration-surreal"),
    feature = "integration-redis"
))]
const BOOT_SCHEMES: [&str; 2] = [FAKE_SCHEME, "direct"];

/// Outcome of running one scenario document: one row per executed
/// action plus the apparatus-class flag for the exit mapping.
pub(super) struct ScenarioDocResult {
    /// Per-action verdict rows, in action order; `endpoint` holds the
    /// row label (`scenario[i] <kind>`, `logs` for the document-level
    /// `logs:` block slot, `finally[i]` for a failed teardown item, or
    /// `shutdown` for the post-verdict shutdown slot).
    pub action_results: Vec<EndpointResult>,
    /// Document-level error (`infra-unavailable`, `partner-bind-failure`,
    /// `full-boot-failure`): apparatus class, exit 2.
    pub doc_error: Option<String>,
    /// Any action failed with an apparatus-class failure
    /// (`action-transport-failure`, `partner-startup-failure`,
    /// `shutdown-failure`, `log-capture-unavailable`): exit 2
    /// regardless of verdict failures.
    pub apparatus: bool,
}

/// Whether a scenario failure is apparatus class (ADR-0069 section 7):
/// the scenario never got a meaningful answer. Classification is by
/// variant, never by message text. Verdict-class failures
/// (`receive-timeout`, `validation-mismatch`) return `false` and map
/// to exit 1. Runtime `scenario-var-unresolved` is apparatus class
/// (bd rc-whof): an unset variable is an authoring bug, not a product
/// failure — CI must not report the SUT failed because the document
/// referenced a variable no `extract` ever set.
pub(super) fn is_apparatus(failure: &camel_integration_test::ScenarioFailure) -> bool {
    use camel_integration_test::ScenarioFailure as F;
    matches!(
        failure,
        F::ActionTransport { .. }
            | F::PartnerStartup { .. }
            | F::ShutdownFailure { .. }
            | F::ArrivalLaneOverflow { .. }
            | F::LogCaptureUnavailable { .. }
            | F::TeardownFailure { .. }
            | F::VarUnresolved { .. }
    )
}

/// The row label for one scenario action: `scenario[i] <kind>`.
pub(crate) fn action_label(
    index: usize,
    action: &camel_integration_test::ScenarioAction,
) -> String {
    use camel_integration_test::ScenarioAction as A;
    let kind = match action {
        A::Send { .. } => "send",
        A::Receive { .. } => "receive",
        A::Sleep { .. } => "sleep",
        A::Sql { .. } => "sql",
        A::RedisDel { .. } => "redis-del",
        A::RedisUnlinkPrefix { .. } => "redis-unlink-prefix",
        A::Validate { .. } => "validate",
        _ => "action",
    };
    format!("scenario[{index}] {kind}")
}

/// Maps a whole-document `DocumentOutcome` to per-action rows plus the
/// apparatus flag. `per_action[i]` is action `i` — the runner stops at
/// the first failure, so indices align with `doc.scenario`. Shared by
/// the smoke and full-boot paths.
fn outcome_rows(
    doc: &camel_integration_test::ScenarioDocument,
    outcome: &camel_integration_test::DocumentOutcome,
) -> (Vec<EndpointResult>, bool) {
    let mut apparatus = false;
    let mut action_results: Vec<EndpointResult> = outcome
        .per_action
        .iter()
        .enumerate()
        .map(|(index, result)| {
            let label = action_label(index, &doc.scenario[index]);
            match result {
                Ok(_) => EndpointResult {
                    endpoint: label,
                    outcome: Ok(()),
                    detail: None,
                },
                Err(failure) => {
                    apparatus = apparatus || is_apparatus(failure);
                    EndpointResult {
                        endpoint: label,
                        outcome: Err(failure.to_string()),
                        detail: None,
                    }
                }
            }
        })
        .collect();
    // Document-level `logs:` block violation (rc-tdgh5): verdict class
    // (exit 1), never apparatus — the actions all passed, so the system
    // under test answered meaningfully and only the log assertion
    // failed. The row rides `action_results`, so the caller's `failed`
    // counter and the JUnit report pick it up exactly like an action
    // failure; without it a violated block would report PASS, exit 0.
    if let Some(diagnostic) = &outcome.logs_failure {
        action_results.push(EndpointResult {
            endpoint: "logs".to_string(),
            outcome: Err(diagnostic.clone()),
            detail: None,
        });
    }
    (action_results, apparatus)
}

/// Renders the post-verdict teardown rows: one `finally[i]` row per
/// failed `per_teardown` entry, in declared order. The `final_failure`
/// slot itself renders nothing here — a `TeardownFailure` is already
/// represented by its own `finally[i]` row, and a shutdown failure
/// renders from the shutdown `Err` in the run path — so every failure
/// renders exactly once from its own source.
pub(super) fn final_failure_rows(
    outcome: &camel_integration_test::DocumentOutcome,
) -> Vec<EndpointResult> {
    outcome
        .per_teardown
        .iter()
        .enumerate()
        .filter_map(|(index, result)| match result {
            Ok(()) => None,
            Err(failure) => Some(EndpointResult {
                endpoint: format!("finally[{index}]"),
                outcome: Err(failure.to_string()),
                detail: None,
            }),
        })
        .collect()
}

/// The scheme (text before the first `:`) of an endpoint URI.
fn scheme_of(endpoint: &str) -> &str {
    endpoint.split(':').next().unwrap_or(endpoint)
}

/// The `send`/`receive` endpoint references a scenario wires, in
/// declaration order, deduplicated by endpoint URI. A validate
/// action's object-form partner target carrying `provisioning:
/// harness` self-declares its harness reference (the grammar Task 1
/// of validate-partner-self-declare pinned), so it wires exactly like
/// a send/receive reference: the `seen` dedup below prevents
/// double-wiring when a send/receive also names the URI, and a
/// plain-string target (no provisioning) stays inert.
fn wire_endpoint_refs(
    doc: &camel_integration_test::ScenarioDocument,
) -> Vec<&camel_integration_test::EndpointRef> {
    use camel_integration_test::{Provisioning, ScenarioAction as A, ScenarioTarget};
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for action in &doc.scenario {
        let reference = match action {
            A::Send { to, .. } => to,
            A::Receive { from, .. } => from,
            A::Validate {
                target: ScenarioTarget::Partner(ep),
                ..
            } if ep.provisioning == Some(Provisioning::Harness) => ep,
            _ => continue,
        };
        if seen.insert(reference.endpoint.clone()) {
            out.push(reference);
        }
    }
    out
}

/// Whether a wired reference is the map form (`provisioning: harness`)
/// pointing at an `http` endpoint — the only references the driver
/// binds a partner for, and the only keys a `partners:` entry may name.
#[cfg(feature = "integration-http")]
fn is_harness_http(reference: &camel_integration_test::EndpointRef) -> bool {
    use camel_integration_test::Provisioning;
    reference.provisioning == Some(Provisioning::Harness)
        && scheme_of(&reference.endpoint) == "http"
}

/// The scripted responses a document's `partners:` entry maps to, for
/// one endpoint key: a thin delegate to the canonical mapping
/// `camel_integration_test::partner_scripts_for`, so the
/// grammar-to-wire semantics live in one place.
#[cfg(feature = "integration-http")]
fn partner_scripts_for(
    doc: &camel_integration_test::ScenarioDocument,
    endpoint: &str,
) -> Option<Vec<camel_integration_test::ScriptedResponse>> {
    camel_integration_test::partner_scripts_for(doc, endpoint)
}

/// The partner-bind sub-step of the full-boot path, extracted for test
/// access: one scripted or permissive listener per harness
/// `http` reference (ADR-0069 sections 8-9). The binding scope is
/// deliberate — ONLY the map form with `provisioning: harness` gets a
/// partner. A plain-string endpoint ref gets none: a plain-string send
/// dials its literal interpolated URI (the inbound-put pattern), and a
/// dynamic `http://${PARTNER}/...` send routes by interpolated
/// authority through the router's wire-target math; binding a
/// plain-string ref would point an unused listener at an address no
/// scenario ever resolves. A scripted partner binds where the document
/// declares a matching `partners:` entry ([`partner_scripts_for`]),
/// permissive 200 otherwise. Returns the adapter map keyed by declared
/// endpoint plus the harness-provisioned env tier (the
/// `http://host:port` form route files interpolate), or the
/// `partner-bind-failure` doc error.
#[cfg(feature = "integration-http")]
async fn bind_partners(
    doc: &camel_integration_test::ScenarioDocument,
    wired: &[&camel_integration_test::EndpointRef],
) -> Result<
    (
        std::collections::BTreeMap<String, Box<dyn camel_integration_test::PartnerAdapter>>,
        std::collections::BTreeMap<String, String>,
    ),
    String,
> {
    use camel_integration_test::HttpPartner;
    let mut adapters: std::collections::BTreeMap<
        String,
        Box<dyn camel_integration_test::PartnerAdapter>,
    > = std::collections::BTreeMap::new();
    let mut harness_provisioned: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    for reference in wired {
        let endpoint = &reference.endpoint;
        if !is_harness_http(reference) {
            continue;
        }
        let partner = match partner_scripts_for(doc, endpoint) {
            Some(scripts) => HttpPartner::start(scripts).await,
            None => HttpPartner::start_permissive(200).await,
        };
        let partner = match partner {
            Ok(partner) => partner,
            Err(e) => {
                return Err(format!("partner-bind-failure: endpoint {endpoint}: {e}"));
            }
        };
        if let Some(bind_var) = &reference.bind_var {
            harness_provisioned
                .insert(bind_var.clone(), format!("http://{}", partner.bound_addr()));
        }
        adapters.insert(endpoint.clone(), Box::new(partner));
    }
    Ok((adapters, harness_provisioned))
}

/// Runs one scenario document.
///
/// Path selection: when this build provides every wire scheme the
/// document uses beyond `fake` — `integration-http` built in, endpoints
/// only `direct`/`http`/`fake` — the document runs through the embedded
/// full boot ([`run_scenario_full_boot`]). An all-`fake:` document whose
/// routes invoke a bean also full-boots ([`doc_invokes_beans`]): smoke
/// cannot resolve beans. Otherwise the no-boot fake smoke path applies,
/// which reports the first scheme without an adapter as
/// `infra-unavailable` (apparatus class, exit 2) — never a silent
/// `ReceiveTimeout` verdict failure. A build with no full boot reports
/// the same `infra-unavailable` class for a bean-invoking document.
///
/// `root` is the project root holding `Camel.toml`; v1 keeps the
/// document in the project root, so the caller passes the document's
/// directory.
pub(super) async fn run_scenario_doc(
    doc: &camel_integration_test::ScenarioDocument,
    root: &Path,
) -> ScenarioDocResult {
    // Log-capture seat (rc-tdgh5), scenario documents ONLY: claim the
    // process's tracing seat before this document's first boot,
    // unconditionally and idempotently (the AtomicBool makes repeats
    // cheap). Both execution paths below — full boot and fake smoke —
    // run behind this call, so the first scenario document in any
    // directory wins the first-wins try_init before any boot; a later
    // non-logs scenario boot degrades to warn-and-skip. The LEAN/unit
    // tier never enters this function, so its byte-pinned output and
    // the composition root's config-driven subscriber stay untouched.
    camel_integration_test::ensure_capture_subscriber();
    let wired = wire_endpoint_refs(doc);
    #[cfg(any(
        feature = "integration-http",
        feature = "integration-sql",
        feature = "integration-surreal",
        feature = "integration-redis"
    ))]
    {
        if needs_catalog_boot(doc)
            || (wired.iter().any(|r| scheme_of(&r.endpoint) != FAKE_SCHEME)
                && wired
                    .iter()
                    .all(|r| BOOT_SCHEMES.contains(&scheme_of(&r.endpoint))))
        {
            return run_scenario_full_boot(doc, root).await;
        }
        // Bean carve-out: an all-`fake:` document whose routes invoke a
        // bean runs through the full boot BY DEFINITION ([`doc_invokes_beans`]).
        // The predicate keeps the smoke outcome for every document the
        // scheme predicate above did not select on a boot scheme: a wired
        // scheme outside `BOOT_SCHEMES` still reaches the smoke path's
        // `infra-unavailable` adapter error.
        if wired.iter().all(|r| scheme_of(&r.endpoint) == FAKE_SCHEME)
            && doc_invokes_beans(doc, root)
        {
            return run_scenario_full_boot(doc, root).await;
        }
    }
    #[cfg(not(any(
        feature = "integration-http",
        feature = "integration-sql",
        feature = "integration-surreal",
        feature = "integration-redis"
    )))]
    {
        // No full boot in this build: a bean-invoking document must not
        // smoke silently, so it reports the existing apparatus class with
        // the same shape the smoke path uses for a missing adapter. The
        // all-`fake:` predicate keeps every other document's outcome.
        if wired.iter().all(|r| scheme_of(&r.endpoint) == FAKE_SCHEME)
            && doc_invokes_beans(doc, root)
        {
            return ScenarioDocResult {
                action_results: Vec::new(),
                doc_error: Some(
                    "infra-unavailable: document invokes bean steps that need the full boot; \
                     this build provides no full boot (integration features off)"
                        .to_string(),
                ),
                apparatus: true,
            };
        }
    }
    run_scenario_fake_smoke(doc, &wired).await
}

/// Whether the document demands the booted datasource catalog even
/// though it wires no boot scheme — the scheme predicate in
/// [`run_scenario_doc`] alone would never select the full boot for it.
///
/// A `sql:` action full-boots in every build that executes it (bd
/// rc-25lup.1): seeding rides the booted cascade's datasource catalog.
/// The parser rejects `sql:` in builds without `integration-sql`, so
/// `has_sql` is `false` there.
///
/// The surreal counterpart (surreal-state-tier task 3.2): a
/// `surreal:` action or a surreal `validate` target full-boots in
/// every build that executes them — seeding and reads ride the same
/// booted datasource catalog. A surreal-only document wires no
/// endpoints (datasource references, the sql precedent), so the scheme
/// predicate alone would never select the full boot for it. The
/// binding itself is feature-gated (has_sql's effective semantics):
/// the parser rejects `surreal:` actions without `integration-surreal`,
/// but the validate target's grammar is UNGATED — a surreal-target
/// document parses in every build. Ungated, `has_surreal` would be
/// `true` in a build without `integration-surreal` and route the
/// document to the full boot, where it fails with a generic
/// full-boot-failure; the gate keeps such a document on the smoke
/// path, where the runner's feature split fires the named demand-gate
/// error at action time.
///
/// The redis-del prepare action (bd rc-6wodc) needs the booted redis
/// datasource, exactly like the redis `validate` target; both select
/// the full boot. The action itself is demand-gated by the parser, but
/// the validate target's grammar is ungated, so `has_redis` keeps the
/// same constant-false twin as `has_surreal`: a redis-target document
/// in a feature-free build stays on the smoke path, where the runner
/// fires the named demand-gate error at action time.
///
/// Both lists count: `finally:` items run as post-verdict teardown
/// through the same runner and the same datasource catalog, so a
/// finally-only prepare action selects the boot on its own
/// (scenario-finally-hooks task 1.5).
// `test` keeps the function compiled for the boot-selection unit
// tests in feature-free builds, where the caller block above is gone.
#[cfg(any(
    test,
    feature = "integration-http",
    feature = "integration-sql",
    feature = "integration-surreal",
    feature = "integration-redis"
))]
pub(super) fn needs_catalog_boot(doc: &camel_integration_test::ScenarioDocument) -> bool {
    use camel_integration_test::ScenarioAction;
    #[cfg(any(feature = "integration-surreal", feature = "integration-redis"))]
    use camel_integration_test::ScenarioTarget;

    let items = || doc.scenario.iter().chain(doc.finally.iter().flatten());

    let has_sql = items().any(|action| matches!(action, ScenarioAction::Sql { .. }));
    #[cfg(feature = "integration-surreal")]
    let has_surreal = items().any(|action| {
        matches!(
            action,
            ScenarioAction::Surreal { .. }
                | ScenarioAction::Validate {
                    target: ScenarioTarget::Surreal(_),
                    ..
                }
        )
    });
    // Feature-off twin: the term below is constant-false, so a
    // surreal-target document never selects the full boot here.
    #[cfg(not(feature = "integration-surreal"))]
    let has_surreal = false;
    #[cfg(feature = "integration-redis")]
    let has_redis = items().any(|action| {
        matches!(
            action,
            ScenarioAction::RedisDel { .. }
                | ScenarioAction::RedisUnlinkPrefix { .. }
                | ScenarioAction::Validate {
                    target: ScenarioTarget::Redis(_),
                    ..
                }
        )
    });
    #[cfg(not(feature = "integration-redis"))]
    let has_redis = false;

    has_sql || has_surreal || has_redis
}

/// Whether the document's route source invokes at least one bean step.
///
/// Only the full boot can resolve a bean: the no-boot smoke path binds
/// fake adapters and registers no registry, so an all-`fake:` document
/// whose routes invoke a bean would pass without ever exercising the
/// bean. The blessed ruling therefore routes such a document through the
/// full boot BY DEFINITION (carve-out) — smoke cannot resolve beans, so
/// the bean steps are the document's demand for the boot. A build with
/// no full boot reports the existing `infra-unavailable` apparatus class
/// instead of silently smoking it.
///
/// Parse/load errors return `false` (fall-through): boot selection may
/// only GROW, so a document the loader cannot read keeps exactly today's
/// outcome, and whichever path runs reports the load error itself.
///
/// Both file forms anchor like [`super::runner::load_routes`]:
/// `routeFilesFromRoot` joins against `root` (the project root holding
/// `Camel.toml`), `routeFiles` against the document's own directory.
/// Interpolation reads the document `env:` map — the base layer of the
/// boot's `LayeredEnv`; ambient is never consulted. Inline routes are
/// already parsed `Vec<RouteDefinition>` (the load rejects inline
/// scenario routes, rc-9dpx); the arm is defense-in-depth.
fn doc_invokes_beans(doc: &camel_integration_test::ScenarioDocument, root: &Path) -> bool {
    use camel_integration_test::RouteSource;

    let lookup = |name: &str| doc.env.as_ref().and_then(|env| env.get(name).cloned());
    let mut files = Vec::new();
    match &doc.route_source {
        RouteSource::Inline(defs) => {
            return !super::beans::collect_bean_calls(defs).is_empty();
        }
        RouteSource::RouteFiles(paths) => {
            let Some(doc_dir) = doc.source_path.parent() else {
                return false;
            };
            files.extend(paths.iter().map(|path| doc_dir.join(path)));
        }
        RouteSource::RouteFilesFromRoot(paths) => {
            files.extend(paths.iter().map(|path| root.join(path)));
        }
        // `RouteSource` is `#[non_exhaustive]` in a foreign crate: a
        // future form must default to "not a bean document", never to a
        // closed match.
        _ => return false,
    }
    for path in files {
        let Ok(defs) = camel_dsl::load_from_file_with_env(&path, &lookup) else {
            return false;
        };
        if !super::beans::collect_bean_calls(&defs).is_empty() {
            return true;
        }
    }
    false
}

/// The no-boot fake smoke path (ADR-0069 section 5, pre-boot harness):
/// every wired endpoint must be `fake:` — bind one scripted-empty
/// [`FakeAdapter`] per endpoint URI and run the whole document through
/// the shared `run_scenario_document` (available in every build; the
/// fake adapters need no boot).
///
/// LOAD-TIME ADAPTER COVERAGE (Task 2.4 review carry-forward): an
/// endpoint whose scheme has no adapter in this build is reported as
/// `infra-unavailable` naming the adapter. The map covers every wired
/// endpoint by construction: each one is either bound as `fake:` or
/// reported missing above (coverage is debug-asserted). No boot exists
/// on this path, so no shutdown site exists.
async fn run_scenario_fake_smoke(
    doc: &camel_integration_test::ScenarioDocument,
    wired: &[&camel_integration_test::EndpointRef],
) -> ScenarioDocResult {
    use camel_integration_test::{FakeAdapter, PartnerRouter, ScenarioVars};

    // Build the adapter map keyed by exact endpoint URI.
    let mut adapters: std::collections::BTreeMap<
        String,
        Box<dyn camel_integration_test::PartnerAdapter>,
    > = std::collections::BTreeMap::new();
    let mut missing: Vec<(&str, &str)> = Vec::new();
    for reference in wired {
        let endpoint = reference.endpoint.as_str();
        if scheme_of(endpoint) == FAKE_SCHEME {
            adapters.insert(
                endpoint.to_string(),
                Box::new(FakeAdapter::scripted(Vec::new())),
            );
        } else {
            missing.push((endpoint, scheme_of(endpoint)));
        }
    }
    if let Some((endpoint, scheme)) = missing.first() {
        return ScenarioDocResult {
            action_results: Vec::new(),
            doc_error: Some(format!(
                "infra-unavailable: endpoint {endpoint} needs the {scheme} partner adapter; \
                 this build provides {}",
                provided_adapters()
            )),
            apparatus: true,
        };
    }
    // Coverage invariant of the rule above: every wired endpoint is
    // either bound as `fake:` or was reported missing (early return).
    debug_assert!(
        wired
            .iter()
            .all(|reference| adapters.contains_key(&reference.endpoint))
    );
    let router = PartnerRouter::new(adapters);

    let mut vars = ScenarioVars::new();
    // No boot on the smoke path: no datasource catalog exists, so a
    // `sql:` action (unreachable here — the parser gated it) fails
    // closed through the runner's None arm.
    let outcome =
        camel_integration_test::run_scenario_document(doc, &router, &mut vars, None).await;
    let (mut action_results, mut apparatus) = outcome_rows(doc, &outcome);
    // Teardown runs on this path too: a failed `finally:` item renders
    // its `finally[i]` row and trips the apparatus class exactly like
    // the full-boot assembly (task 1.5 owns boot selection, not this).
    action_results.extend(final_failure_rows(&outcome));
    apparatus |= outcome
        .per_teardown
        .iter()
        .any(|result| matches!(result, Err(failure) if is_apparatus(failure)));
    ScenarioDocResult {
        action_results,
        doc_error: None,
        apparatus,
    }
}

/// ADR-0051 positive secret rule: the booted context's `http` component
/// metadata classifies secret query options; the router masks their
/// values from every wire-path diagnostic.
#[cfg(feature = "integration-http")]
async fn http_secret_query_keys(
    ctx: &std::sync::Arc<tokio::sync::Mutex<camel_core::CamelContext>>,
) -> Vec<String> {
    ctx.lock()
        .await
        .component_metadata("http")
        .map(|metadata| {
            metadata
                .uri_options
                .iter()
                .filter(|option| option.secret)
                .map(|option| option.name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The full-boot harness env tier: the partner `bindVar` map merged with
/// the document's harness-minted namespace values.
///
/// The parser rejects a namespace bindVar equal to a partner bindVar at
/// load (task 3.1, both directions), so the two maps are disjoint by construction;
/// the fold is a `BTreeMap::extend`, which means a hypothetical clash
/// would resolve to the mint.
#[cfg(any(
    test,
    feature = "integration-http",
    feature = "integration-sql",
    feature = "integration-surreal",
    feature = "integration-redis"
))]
pub(super) fn harness_env_bindings(
    mut partners: std::collections::BTreeMap<String, String>,
    doc: &camel_integration_test::ScenarioDocument,
) -> std::collections::BTreeMap<String, String> {
    partners.extend(doc.minted_namespaces.clone());
    partners
}

/// The full-boot path (ADR-0069 sections 4-5, 10): bind one
/// [`HttpPartner`] per harness `http` endpoint (each binds
/// `127.0.0.1:0`; every harness-provisioned `bindVar` — partner bindVars
/// plus the document's minted namespaces — lands in the harness
/// tier of the [`LayeredEnv`], winning over the document env), boot the real composition root through `boot_scenario`, execute the
/// whole document through `run_scenario_document`, then
/// `boot.shutdown(&mut ctx)` — log-and-continue: a shutdown failure is
/// recorded in the outcome's `final_failure` slot and rendered as the
/// `shutdown-failure` row after the recorded verdict (apparatus class,
/// exit 2); it never masks the verdict. Partners are
/// caller-owned here: they bind before the boot and drop with the
/// router after the teardown.
///
/// Route stimulus for `direct:` sends rides the booted context's own
/// producer path ([`DirectStimulus`]), the same mechanism the
/// integration-tier crate's e2e tests use — the partner schemes
/// dispatch through the `PartnerRouter`.
///
/// Partner listeners are harness-scoped: only map-form references with
/// `provisioning: harness` bind one ([`bind_partners`]); a
/// scripted partner binds where the document's `partners:` entry
/// declares the key, a non-consuming permissive 200 default
/// ([`HttpPartner::start_permissive`]) otherwise — every unmatched
/// request gets it for the document's lifetime, because outbound
/// scenarios validate arrivals on the wire, not responses.
#[cfg(any(
    feature = "integration-http",
    feature = "integration-sql",
    feature = "integration-surreal",
    feature = "integration-redis"
))]
async fn run_scenario_full_boot(
    doc: &camel_integration_test::ScenarioDocument,
    root: &Path,
) -> ScenarioDocResult {
    use camel_integration_test::{
        DirectStimulus, EndpointRef, FakeAdapter, LayeredEnv, PartnerRouter, ScenarioFailure,
        ScenarioVars, ambient_std, boot_scenario, run_scenario_document,
    };
    use std::sync::Arc;
    use tokio::sync::Mutex;

    let wired = wire_endpoint_refs(doc);

    // HTTP-only partner setup (ADR-0069 sections 8-9): the partners
    // reverse cross-check moved into `parse_scenario_document`
    // (library/CLI parity, bd rc-ilqg); the listener binds compile
    // only with `integration-http`, so an sql-only build links and
    // full-boots `sql:` documents without any partner machinery.
    #[cfg(feature = "integration-http")]
    let (mut adapters, harness_provisioned) = {
        // (a) Partners first: bind one listener per harness `http`
        // endpoint (plain-string refs get none — their sends dial the
        // literal interpolated URI), fold each env-tier bindVar into
        // the harness-provisioned tier.
        match bind_partners(doc, &wired).await {
            Ok((adapters, harness_provisioned)) => (adapters, harness_provisioned),
            Err(doc_error) => {
                return ScenarioDocResult {
                    action_results: Vec::new(),
                    doc_error: Some(doc_error),
                    apparatus: true,
                };
            }
        }
    };
    #[cfg(not(feature = "integration-http"))]
    let (mut adapters, harness_provisioned): (
        std::collections::BTreeMap<String, Box<dyn camel_integration_test::PartnerAdapter>>,
        std::collections::BTreeMap<String, String>,
    ) = (
        std::collections::BTreeMap::new(),
        std::collections::BTreeMap::new(),
    );

    // (b) The layered environment: harness-provisioned bindings (partner
    // bindVars plus the document's minted namespaces, folded by
    // [`harness_env_bindings`]) win over the document env; ambient reads
    // stay behind the passthrough allowlist.
    let env = LayeredEnv::new(
        doc.env.clone().unwrap_or_default(),
        harness_env_bindings(harness_provisioned, doc),
        doc.env_passthrough.clone().unwrap_or_default(),
        ambient_std(),
    );

    // (c) The real boot: sealed config load, component cascade, route
    // source, context start.
    let run = match boot_scenario(doc, root, &env).await {
        Ok(run) => run,
        Err(e) => {
            // Document-error class by variant (the camel-integration-test
            // convention: classification by variant, never message text —
            // see the variant→class map in document.rs "Errors"): an
            // AuthProviderUnavailable rejection (keycloak/oidc config in
            // the offline tier, scenario-shared-boot task 3.1) is the
            // infra-unavailable class; every other boot failure keeps
            // full-boot-failure.
            let class = matches!(e, camel_api::CamelError::AuthProviderUnavailable(_))
                .then_some("infra-unavailable")
                .unwrap_or("full-boot-failure");
            return ScenarioDocResult {
                action_results: Vec::new(),
                doc_error: Some(format!("{class}: scenario boot failed: {e}")),
                apparatus: true,
            };
        }
    };
    let ctx = Arc::new(Mutex::new(run.ctx));

    // (d) Complete the router: `direct:` sends stimulate the booted
    // context; `fake:` endpoints keep the in-memory adapter.
    for reference in &wired {
        match scheme_of(&reference.endpoint) {
            "direct" => {
                adapters.insert(
                    reference.endpoint.clone(),
                    Box::new(DirectStimulus::new(Arc::clone(&ctx))),
                );
            }
            FAKE_SCHEME => {
                adapters.insert(
                    reference.endpoint.clone(),
                    Box::new(FakeAdapter::scripted(Vec::new())),
                );
            }
            _ => {}
        }
    }
    let router = PartnerRouter::new(adapters);

    // ADR-0051 positive secret rule — see `http_secret_query_keys`.
    #[cfg(feature = "integration-http")]
    router.set_secret_query_keys(http_secret_query_keys(&ctx).await);

    // The single datasource catalog of the booted cascade (bd
    // rc-25lup.1): `sql:` actions resolve their pools through it, so
    // the seeds land in the same pools the routes use.
    let datasource_catalog = run.boot.datasource_catalog();

    // (e) The whole document through the shared runner: one row per
    // executed action, stop at the first failure. The scenario-tier
    // bindVars carry the partner's `host:port` authority (so a
    // scenario string addresses the partner as
    // `http://${NAME}/...`); the env tier above keeps the
    // `http://host:port` form for route files.
    let mut vars = ScenarioVars::new();
    let wired_refs: Vec<EndpointRef> = wired.iter().map(|r| (*r).clone()).collect();
    camel_integration_test::runner::fill_bind_vars(&wired_refs, &router, &mut vars);
    let mut outcome =
        run_scenario_document(doc, &router, &mut vars, Some(&datasource_catalog)).await;
    let (mut action_results, mut apparatus) = outcome_rows(doc, &outcome);

    // (f) Teardown, log-and-continue: a shutdown failure never masks
    // the recorded verdict; it fills the outcome's post-verdict
    // `final_failure` slot through `record_shutdown_failure` (only when
    // the slot is still empty — a teardown failure the runner recorded
    // wins), and the row below renders from the `Err` value itself,
    // never from the slot: shutdown is the only source of a
    // `shutdown-failure` row. Apparatus class, exit 2.
    let mut shutdown_failure: Option<ScenarioFailure> = None;
    {
        let mut guard = ctx.lock().await;
        if let Err(e) = run.boot.shutdown(&mut guard).await {
            // log-policy: system-broken
            tracing::error!("scenario boot shutdown failed: {e}");
            let failure = ScenarioFailure::ShutdownFailure {
                message: e.to_string(),
            };
            outcome.record_shutdown_failure(failure.clone());
            shutdown_failure = Some(failure);
        }
    }
    // Teardown rows first (one per failed `finally:` item, from the
    // `per_teardown` source), then the unconditional shutdown row.
    action_results.extend(final_failure_rows(&outcome));
    if let Some(failure) = &shutdown_failure {
        apparatus = true;
        action_results.push(EndpointResult {
            endpoint: "shutdown".to_string(),
            outcome: Err(failure.to_string()),
            detail: None,
        });
    }
    // A teardown failure is apparatus class: the scenario's answer is
    // already fixed, but the harness's own cleanup failed (exit 2).
    apparatus |= outcome
        .per_teardown
        .iter()
        .any(|result| matches!(result, Err(failure) if is_apparatus(failure)));

    ScenarioDocResult {
        action_results,
        doc_error: None,
        apparatus,
    }
}

#[cfg(all(test, feature = "integration-http"))]
#[path = "scenario_tests.rs"]
mod tests;

/// Boot-selection locks (scenario-finally-hooks task 1.5): the scan
/// reads the post-verdict `finally:` list exactly like the `scenario:`
/// list, and a `redis-del` prepare action selects the full boot like
/// its `scenario:` counterpart.
#[cfg(test)]
mod boot_selection_tests {
    use camel_integration_test::{RouteSource, ScenarioAction, ScenarioDocument};
    use std::collections::BTreeMap;
    use std::time::Duration;

    /// A directly-constructed document: the struct fields are pub, so
    /// boot selection is testable without the parser (and without its
    /// demand gates).
    fn document(
        scenario: Vec<ScenarioAction>,
        finally: Option<Vec<ScenarioAction>>,
    ) -> ScenarioDocument {
        ScenarioDocument {
            source_path: std::path::PathBuf::new(),
            route_source: RouteSource::RouteFiles(Vec::new()),
            scenario,
            finally,
            partners: None,
            env: None,
            env_passthrough: None,
            profile: None,
            send_deadline: None,
            inbound: None,
            logs: None,
            namespaces: Vec::new(),
            minted_namespaces: BTreeMap::new(),
        }
    }

    fn sleep() -> ScenarioAction {
        ScenarioAction::Sleep {
            duration: Duration::from_millis(1),
        }
    }

    /// A feature-free document with no datasource demand anywhere must
    /// keep the no-boot smoke path.
    #[test]
    fn finally_sleep_only_stays_smoke() {
        let doc = document(vec![sleep()], Some(vec![sleep()]));
        assert!(
            !super::needs_catalog_boot(&doc),
            "only sleep actions: the document selects the smoke path"
        );
    }

    /// A `sql:` prepare action in the `finally:` list demands the booted
    /// datasource catalog, exactly like a `scenario:` one.
    #[cfg(feature = "integration-sql")]
    #[test]
    fn finally_sql_selects_full_boot() {
        let doc = document(
            vec![sleep()],
            Some(vec![ScenarioAction::Sql {
                datasource: "db".to_string(),
                prepare: vec!["DELETE FROM t".to_string()],
            }]),
        );
        assert!(
            super::needs_catalog_boot(&doc),
            "a finally sql prepare action selects the full boot"
        );
    }

    /// A `redis-del` prepare action wires no endpoint and pairs with no
    /// validate target: the scan itself must select the full boot.
    #[cfg(feature = "integration-redis")]
    #[test]
    fn scenario_redis_del_alone_selects_full_boot() {
        let doc = document(
            vec![ScenarioAction::RedisDel {
                datasource: "cache".to_string(),
                keys: vec!["k".to_string()],
            }],
            None,
        );
        assert!(
            super::needs_catalog_boot(&doc),
            "a lone redis-del action selects the full boot"
        );
    }

    /// A `redis-del` prepare action in the `finally:` list selects the
    /// full boot like a `scenario:` one.
    #[cfg(feature = "integration-redis")]
    #[test]
    fn finally_redis_del_selects_full_boot() {
        let doc = document(
            vec![sleep()],
            Some(vec![ScenarioAction::RedisDel {
                datasource: "cache".to_string(),
                keys: vec!["k".to_string()],
            }]),
        );
        assert!(
            super::needs_catalog_boot(&doc),
            "a finally redis-del action selects the full boot"
        );
    }
}
