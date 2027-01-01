use camel_api::SpanKindHint;
use std::sync::Arc;
use std::time::Duration;

const DEFAULT_FUNCTION_TIMEOUT_MS: u64 = 5000;

use camel_api::aggregator::{
    AggregationStrategy as AggregatorStrategy, AggregatorConfig, CorrelationStrategy,
};
use camel_api::body_converter::BodyType;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::multicast::{MulticastConfig, MulticastStrategy};
use camel_api::splitter::{
    AggregationStrategy as SplitAggregation, DEFAULT_TRACE_ITEM_THRESHOLD, SplitterConfig,
    split_body_json_array, split_body_lines,
};
use camel_api::{
    BoxProcessor, CamelError, CanonicalConcurrencySpec, CanonicalFieldLoss, CanonicalLossReport,
    CanonicalRouteSpec, CircuitBreakerConfig, ConfigValidationError, DEFAULT_MAX_DELAY_MS,
    DelayConfig, IdentityProcessor, LoadBalanceStrategy, LoadBalancerConfig, ThrottleStrategy,
    ThrottlerConfig, canonical_contract_rejection_reason,
    loop_eip::MAX_LOOP_ITERATIONS,
    runtime::{
        CanonicalAggregateSpec, CanonicalAggregateStrategySpec, CanonicalCircuitBreakerSpec,
        CanonicalSplitAggregationSpec, CanonicalSplitExpressionSpec, CanonicalStepSpec,
        CanonicalWhenSpec,
    },
};
use camel_component_api::ConcurrencyModel;
use camel_core::route::{
    BuilderStep, CompiledStep, DeclarativeWhenStep, DoTryCatchClauseBuilder, DoTryFinallyBuilder,
    PipelineRuntimeCtx, RouteDefinition, compose_pipeline,
};
use camel_processor::{
    ConvertBodyTo, JsonSchemaValidateService, LogLevel, MarshalService, StreamCacheService,
    UnmarshalService, builtin_data_format_with_config,
};

use crate::model::{
    AggregateStepDef, AggregateStrategyDef, BeanStepDef, BodyTypeDef, CacheInvalidateStepDef,
    ChoiceStepDef, ClaimCheckStepDef, DataFormatDef, DeclarativeCircuitBreaker,
    DeclarativeConcurrency, DeclarativeErrorHandler, DeclarativeRedeliveryPolicy, DeclarativeRoute,
    DeclarativeStep, DelayStepDef, DynamicRouterStepDef, EnrichStepDef, FunctionStepDef,
    IdempotentConsumerStepDef, LanguageExpressionDef, LoadBalanceStepDef, LoadBalanceStrategyDef,
    LogLevelDef, LogStepDef, LoopStepDef, MulticastAggregationDef, MulticastStepDef,
    RecipientListStepDef, RemoveHeaderStepDef, RoutingSlipStepDef, SamplingStepDef, ScriptStepDef,
    SecurityCompileContext, SetBodyStepDef, SetHeaderStepDef, SetPropertyStepDef, SortStepDef,
    SplitAggregationDef, SplitExpressionDef, SplitStepDef, ThrottleStepDef, ThrottleStrategyDef,
    ThrowStepDef, ToStepDef, ValueSourceDef, WireTapStepDef,
};

/// The manager-resolution seam threaded from the load entry to the lowering
/// fan-in: answers "is a [`camel_api::TransactionManager`] registered for
/// this datasource?".
///
/// Production loads pass `None`: no registry is in scope at parse time, so
/// the walk runs its structural + per-arm checks and the manager gate defers
/// to route build (the camel-core registration seam, which resolves against
/// the registry). The resolver-parameterized test seam passes `Some(resolver)`;
/// there a supplied-but-missing datasource still fails `ManagerMissing` from
/// the walk tail AFTER the per-arm checks (the frozen walk precedence, one
/// visitor).
type ResolveManager<'a> =
    Option<&'a dyn Fn(&str) -> Option<Arc<dyn camel_api::TransactionManager>>>;

fn require_authenticator(
    ctx: &SecurityCompileContext,
    mode: &str,
    provider: Option<&str>,
) -> Result<std::sync::Arc<dyn camel_auth::TokenAuthenticator>, CamelError> {
    match ctx.authenticator_for(provider) {
        Ok(Some(auth)) => Ok(auth),
        Ok(None) => Err(CamelError::RouteError(format!(
            "route requires an authenticator: configure one of [security.keycloak], [security.oidc], [security.native] in Camel.toml (security_policy with {})",
            mode
        ))),
        Err(e) => Err(CamelError::RouteError(e)),
    }
}

/// Map the DSL credential-source list to the `camel_api` contract form.
/// An absent key defaults to header-only extraction (fail-closed, ADR-0033).
fn map_credential_sources(
    sources: Option<Vec<crate::route_ast::CredentialSourceDsl>>,
) -> Vec<camel_api::security_policy::CredentialSource> {
    match sources {
        None => vec![camel_api::security_policy::CredentialSource::AuthorizationHeader],
        Some(list) => list
            .into_iter()
            .map(|s| match s {
                crate::route_ast::CredentialSourceDsl::AuthorizationHeader => {
                    camel_api::security_policy::CredentialSource::AuthorizationHeader
                }
                crate::route_ast::CredentialSourceDsl::QueryParam { param } => {
                    camel_api::security_policy::CredentialSource::QueryParam { param }
                }
                crate::route_ast::CredentialSourceDsl::Cookie { name } => {
                    camel_api::security_policy::CredentialSource::Cookie { name }
                }
                crate::route_ast::CredentialSourceDsl::Header { name } => {
                    camel_api::security_policy::CredentialSource::Header { name }
                }
            })
            .collect(),
    }
}

/// A lowered security policy: the pipeline gate config, the resolved
/// legacy authenticator, and the kernel plan inputs (declared provider name
/// and route-level audience override, Task 1.8). The plan inputs are `None`
/// for the authorization-only forms.
///
/// `requirements` is what this policy's extension point declares to the host.
/// A built-in roles/scopes policy is a pure matcher, but it only runs after
/// the context's authenticator, so its declaration is the authenticator's
/// (default unknown). A registry-resolved policy is code the DSL cannot see
/// into: it stays unknown.
struct CompiledSecurityPolicy {
    config: camel_api::security_policy::SecurityPolicyConfig,
    authenticator: Option<std::sync::Arc<dyn camel_auth::TokenAuthenticator>>,
    plan_provider: Option<String>,
    plan_audiences: Option<Vec<String>>,
    requirements: camel_api::HostRequirements,
}

fn compile_security_policy(
    def: crate::model::DeclarativeSecurityPolicy,
    ctx: &SecurityCompileContext,
) -> Result<CompiledSecurityPolicy, CamelError> {
    match def {
        crate::model::DeclarativeSecurityPolicy::Roles {
            roles,
            all_required,
            credential_sources,
            provider,
            audiences,
        } => {
            let auth = require_authenticator(ctx, "roles", provider.as_deref())?;
            let sources = map_credential_sources(credential_sources);
            let policy = camel_auth::RolePolicy::new(roles, all_required);
            Ok(CompiledSecurityPolicy {
                config: camel_api::security_policy::SecurityPolicyConfig::new(policy)
                    .with_credential_sources(sources),
                authenticator: Some(auth),
                plan_provider: provider,
                plan_audiences: audiences,
                requirements: ctx.authenticator_requirements.clone(),
            })
        }
        crate::model::DeclarativeSecurityPolicy::Scopes {
            scopes,
            all_required,
            credential_sources,
            provider,
            audiences,
        } => {
            let auth = require_authenticator(ctx, "scopes", provider.as_deref())?;
            let sources = map_credential_sources(credential_sources);
            let policy = camel_auth::ScopePolicy::new(scopes, all_required);
            Ok(CompiledSecurityPolicy {
                config: camel_api::security_policy::SecurityPolicyConfig::new(policy)
                    .with_credential_sources(sources),
                authenticator: Some(auth),
                plan_provider: provider,
                plan_audiences: audiences,
                requirements: ctx.authenticator_requirements.clone(),
            })
        }
        crate::model::DeclarativeSecurityPolicy::Ref { name } => {
            let registry = ctx.registry.as_ref().ok_or_else(|| {
                CamelError::RouteError(
                    "security_policy with ref requires a SecurityPolicyRegistry".into(),
                )
            })?;
            let policy = registry.get(&name).ok_or_else(|| {
                CamelError::RouteError(format!(
                    "security_policy ref '{}' not found in SecurityPolicyRegistry",
                    name
                ))
            })?;
            Ok(CompiledSecurityPolicy {
                config: camel_api::security_policy::SecurityPolicyConfig::from_arc(policy),
                authenticator: None,
                plan_provider: None,
                plan_audiences: None,
                requirements: camel_api::HostRequirements::unknown(),
            })
        }
        crate::model::DeclarativeSecurityPolicy::Wasm { path, config } => {
            if !config.is_empty() {
                return Err(CamelError::RouteError(
                    "security_policy.wasm.config cannot be set per-route; \
                     configure it in [security.policies.wasm.<name>.config] \
                     in Camel.toml — ADR-0014 §4"
                        .into(),
                ));
            }
            let registry = ctx.registry.as_ref().ok_or_else(|| {
                CamelError::RouteError(
                    "security_policy with wasm requires a SecurityPolicyRegistry".into(),
                )
            })?;
            let policy = registry.get(&path).ok_or_else(|| {
                CamelError::RouteError(format!(
                    "security_policy with wasm: '{}' not found in registry",
                    path
                ))
            })?;
            Ok(CompiledSecurityPolicy {
                config: camel_api::security_policy::SecurityPolicyConfig::from_arc(policy),
                authenticator: None,
                plan_provider: None,
                plan_audiences: None,
                requirements: camel_api::HostRequirements::unknown(),
            })
        }
        crate::model::DeclarativeSecurityPolicy::Permission {
            policy,
            resource,
            action,
            scopes,
            context,
            cache_ttl_secs,
            cache_negative_ttl_secs,
        } => {
            let eval_reg = ctx.evaluator_registry.as_ref().ok_or_else(|| {
                CamelError::RouteError(
                    "security_policy with permission requires a PermissionEvaluatorRegistry".into(),
                )
            })?;
            let evaluator_arc = eval_reg.get(&policy).ok_or_else(|| {
                CamelError::RouteError(format!(
                    "security_policy permission policy '{}' not found in PermissionEvaluatorRegistry",
                    policy
                ))
            })?;
            let mut cache_opts = camel_auth::PermissionCacheOptions::default();
            if let Some(ttl) = cache_ttl_secs {
                cache_opts.positive_ttl = Duration::from_secs(ttl);
            }
            if let Some(ttl) = cache_negative_ttl_secs {
                cache_opts.negative_ttl = Duration::from_secs(ttl);
            }
            let cached = camel_auth::CachingPermissionEvaluator::new(evaluator_arc, cache_opts);
            let policy = camel_auth::PermissionPolicy::new(
                std::sync::Arc::new(cached),
                resource,
                action,
                scopes,
                context,
            );
            Ok(CompiledSecurityPolicy {
                config: camel_api::security_policy::SecurityPolicyConfig::from_arc(
                    std::sync::Arc::new(policy),
                ),
                authenticator: None,
                plan_provider: None,
                plan_audiences: None,
                requirements: camel_api::HostRequirements::unknown(),
            })
        }
    }
}

pub fn compile_declarative_route(route: DeclarativeRoute) -> Result<RouteDefinition, CamelError> {
    compile_declarative_route_with_stream_cache_threshold(
        route,
        camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD,
        SecurityCompileContext::default(),
    )
}

/// Compile a declarative route after validating its `transacted:` blocks.
///
/// Task 3.1 seam (sqltrans, slice 1): [`validate_transacted_blocks`] runs
/// FIRST, against the declarative model (structural checks; the manager
/// resolver is NOT consulted here); the resolver then threads into the
/// lowering fan-in, where the ONE walk resolves the manager AFTER the
/// per-arm checks (frozen walk precedence). This entry is the
/// resolver-parameterized test seam — production loads go through
/// [`compile_declarative_route_with_stream_cache_threshold`], which passes
/// `None` and defers the manager gate to route build.
///
/// The supplied resolver is wrapped in `Some` for the internal seam: a
/// supplied-but-missing datasource still fails `ManagerMissing` here.
///
/// [`validate_transacted_blocks`]: crate::transacted_validation::validate_transacted_blocks
pub fn compile_declarative_route_with(
    route: DeclarativeRoute,
    resolve_manager: &dyn Fn(&str) -> Option<Arc<dyn camel_api::TransactionManager>>,
) -> Result<RouteDefinition, CamelError> {
    compile_declarative_route_with_resolver(
        route,
        Some(resolve_manager),
        camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD,
        SecurityCompileContext::default(),
    )
}

/// Shared lowering path: validate the `transacted:` blocks (structural)
/// strictly before any step is lowered, then compile with `resolve_manager`
/// threaded to the lowering fan-in's walk tail.
///
/// The threshold/security knobs exist only because the production YAML/JSON/
/// template choke point carries them; the resolver seam above uses their
/// defaults.
fn compile_declarative_route_with_resolver(
    route: DeclarativeRoute,
    resolve_manager: ResolveManager<'_>,
    stream_cache_threshold: usize,
    security_ctx: SecurityCompileContext,
) -> Result<RouteDefinition, CamelError> {
    crate::transacted_validation::validate_transacted_blocks(&route)?;
    compile_declarative_route_body(route, stream_cache_threshold, security_ctx, resolve_manager)
}

/// Compile a declarative route with a custom stream-cache threshold.
///
/// This is the production YAML/JSON/template load choke point (`yaml.rs`,
/// `json.rs`, `template/materializer.rs`, and bundle boot through
/// `camel_dsl::parse_yaml_with_threshold_and_security`). It delegates through
/// the resolver seam with `None`: no registry is in scope at parse time.
///
/// Deferral contract (sqltrans, the dark contract is resolved): production
/// loads run the structural + per-arm checks here and DEFER the manager gate
/// to route build (the camel-core registration seam, which resolves against
/// the registry). A per-arm rejection such as transaction-control text is
/// still raised at parse and is never masked by `ManagerMissing`; a missing
/// manager is the registry's phase, not the parser's.
pub fn compile_declarative_route_with_stream_cache_threshold(
    route: DeclarativeRoute,
    stream_cache_threshold: usize,
    security_ctx: SecurityCompileContext,
) -> Result<RouteDefinition, CamelError> {
    compile_declarative_route_with_resolver(route, None, stream_cache_threshold, security_ctx)
}

fn compile_declarative_route_body(
    route: DeclarativeRoute,
    stream_cache_threshold: usize,
    security_ctx: SecurityCompileContext,
    resolve_manager: ResolveManager<'_>,
) -> Result<RouteDefinition, CamelError> {
    validate_route(&route)?;
    let steps = compile_declarative_steps(route.steps, stream_cache_threshold, resolve_manager)?;

    let mut definition = RouteDefinition::new(route.from, steps)
        .with_route_id(route.route_id)
        .with_auto_startup(route.auto_startup)
        .with_startup_order(route.startup_order);

    if let Some(attrs) = route.trace_attributes {
        definition = definition.with_trace_attributes(attrs);
    }

    if let Some(concurrency) = route.concurrency {
        definition = match concurrency {
            DeclarativeConcurrency::Sequential => {
                definition.with_concurrency(ConcurrencyModel::Sequential)
            }
            DeclarativeConcurrency::Concurrent { max } => {
                definition.with_concurrency(ConcurrencyModel::Concurrent { max })
            }
        };
    }

    // The lowering built every extension point of this route, so it can
    // declare what they need. The setters below each reset the route's
    // declaration to unknown (they install code the static walk cannot see),
    // so the union is accumulated from the lowered artifacts and installed
    // ONCE after the last resetting setter.
    let mut extension_requirements = camel_api::HostRequirements::none();
    if let Some(error_handler) = route.error_handler {
        let (config, declared) = compile_error_handler_with(error_handler, resolve_manager)?;
        extension_requirements = declared;
        definition = definition.with_error_handler(config);
    }

    // Business-error-model Task 2.2: the rest-lowering seam carriage rides
    // the compiled definition; camel-core installs it on the consumer
    // registration (ConsumerContext) at start AND resume.
    if let Some(mapping) = route.http_error_mapping {
        definition = definition.with_http_error_mapping(mapping);
    }

    if let Some(mut circuit_breaker) = route.circuit_breaker {
        // Fallback steps stay UNRESOLVED (Vec<BuilderStep>) on the sidecar —
        // camel-core compiles them at route-compile time (registry monopoly).
        let fallback_steps = compile_declarative_steps(
            std::mem::take(&mut circuit_breaker.fallback),
            stream_cache_threshold,
            resolve_manager,
        )?;
        // A fallback makes the breaker an extension point; the sidecar setter
        // resets the declaration, so fold the fallback's walked needs in
        // before re-declaring at the end.
        extension_requirements =
            extension_requirements.union(&extension_requirements_of_steps(&fallback_steps));
        definition = definition
            .with_circuit_breaker_fallback(fallback_steps)
            .with_circuit_breaker(compile_circuit_breaker(circuit_breaker));
    }

    if let Some(sp) = route.security_policy {
        let compiled = compile_security_policy(sp, &security_ctx)?;
        extension_requirements = extension_requirements.union(&compiled.requirements);
        definition = definition.with_security_policy(compiled.config);
        if let Some(auth) = compiled.authenticator {
            definition = definition.with_security_authenticator(auth);
        }
        // Kernel plan inputs (Task 1.8): the declared provider name and
        // route-level audience override ride on the definition; camel-core
        // resolves them against the provider registry at staging time.
        if let Some(provider) = compiled.plan_provider {
            definition = definition.with_security_provider(provider);
        }
        if let Some(audiences) = compiled.plan_audiences {
            definition = definition.with_security_audiences(audiences);
        }
    }

    // Inject the named providers into the route so camel-core can attach them
    // to the consumer SecurityContext (Phase-2 transports resolve providers
    // from there). Empty registry is harmless; only attach when non-empty.
    if security_ctx.provider_reg.is_some() || !security_ctx.providers.is_empty() {
        // Prefer the pre-built registry (carries the authn result cache from
        // camel-cli wiring); fall back to building one from the context.
        // The guard ORs on `provider_reg` so a pre-built registry is never
        // silently dropped when the named-providers map is empty.
        let provider_registry = security_ctx
            .provider_reg
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(security_ctx.provider_registry()));
        definition = definition.with_provider_registry(provider_registry);
    }

    if let Some(uow) = route.unit_of_work {
        definition = definition.with_unit_of_work(uow);
    }

    // Installed after every resetting setter: this is the ONE declaration for
    // the route's error-handler, breaker and security extension points.
    Ok(definition.with_extension_requirements(extension_requirements))
}

/// The requirements a compiled sub-pipeline states through the route walk.
///
/// Used for the circuit-breaker fallback sidecar: installing it resets the
/// route's extension declaration, so the DSL folds the fallback's walked needs
/// back in. Only capabilities belong in a `HostRequirements` declaration;
/// endpoint and named-extension needs are walked at their own locations, and
/// code the walk cannot classify makes the declaration unknown.
fn extension_requirements_of_steps(steps: &[BuilderStep]) -> camel_api::HostRequirements {
    let probe = RouteDefinition::new("direct:__extension_requirements_probe", steps.to_vec());
    let mut capabilities = std::collections::BTreeSet::new();
    let mut unclassified = false;
    for need in camel_core::host_profile::collect_route(&probe) {
        match need.kind {
            camel_core::host_profile::NeedKind::Capability(capability) => {
                capabilities.insert(capability);
            }
            camel_core::host_profile::NeedKind::Unclassified(_) => unclassified = true,
            _ => {}
        }
    }
    if unclassified {
        camel_api::HostRequirements::unknown()
    } else {
        camel_api::HostRequirements::of(capabilities)
    }
}

pub fn compile_declarative_route_to_canonical(
    route: DeclarativeRoute,
    allow_loss: bool,
) -> Result<(CanonicalRouteSpec, Option<CanonicalLossReport>), CamelError> {
    validate_route(&route)?;
    if route.security_policy.is_some() {
        return Err(CamelError::RouteError(
            "routes with security_policy cannot use the canonical/hot-reload path (not yet supported)".into(),
        ));
    }
    if route.http_error_mapping.is_some() {
        // Business-error-model Task 2.2 (review I2): the mapping is never
        // dropped silently on the canonical/hot-reload path.
        if !allow_loss {
            return Err(CamelError::RouteError(
                "routes with http_error_mapping cannot use the canonical/hot-reload path (not yet supported)".into(),
            ));
        }
    }
    if route
        .trace_attributes
        .as_ref()
        .is_some_and(|m| !m.is_empty())
    {
        // Route trace metadata is not part of CanonicalRouteSpec v2: never
        // dropped silently on the canonical/hot-reload path.
        if !allow_loss {
            return Err(CamelError::RouteError(
                "routes with trace cannot use the canonical/hot-reload path (not yet supported)"
                    .into(),
            ));
        }
    }
    if !allow_loss {
        if route.error_handler.is_some() {
            return Err(CamelError::RouteError(
                "routes with error_handler cannot use the canonical/hot-reload path (not yet supported)".into(),
            ));
        }
        if route.unit_of_work.is_some() {
            return Err(CamelError::RouteError(
                "routes with unit_of_work cannot use the canonical/hot-reload path (not yet supported)".into(),
            ));
        }
    }

    let mut report = CanonicalLossReport::default();
    if allow_loss {
        if route.error_handler.is_some() {
            report.dropped_fields.push(CanonicalFieldLoss {
                field: "error_handler",
                reason: "not supported by CanonicalRouteSpec v2".to_string(),
                target_version: camel_api::CANONICAL_CONTRACT_VERSION,
            });
        }
        if route.unit_of_work.is_some() {
            report.dropped_fields.push(CanonicalFieldLoss {
                field: "unit_of_work",
                reason: "not supported by CanonicalRouteSpec v2".to_string(),
                target_version: camel_api::CANONICAL_CONTRACT_VERSION,
            });
        }
        if route.http_error_mapping.is_some() {
            report.dropped_fields.push(CanonicalFieldLoss {
                field: "http_error_mapping",
                reason: "not supported by CanonicalRouteSpec v2".to_string(),
                target_version: camel_api::CANONICAL_CONTRACT_VERSION,
            });
        }
        if route
            .trace_attributes
            .as_ref()
            .is_some_and(|m| !m.is_empty())
        {
            report.dropped_fields.push(CanonicalFieldLoss {
                field: "trace",
                reason: "not supported by CanonicalRouteSpec v2".to_string(),
                target_version: camel_api::CANONICAL_CONTRACT_VERSION,
            });
        }
    }

    let circuit_breaker = route
        .circuit_breaker
        .map(|cb| {
            Ok::<_, CamelError>(CanonicalCircuitBreakerSpec {
                failure_threshold: cb.failure_threshold,
                open_duration_ms: cb.open_duration_ms,
                fallback: compile_declarative_steps_to_canonical(cb.fallback)?,
            })
        })
        .transpose()?;

    let concurrency = match route.concurrency {
        Some(DeclarativeConcurrency::Sequential) => Some(CanonicalConcurrencySpec::Sequential),
        Some(DeclarativeConcurrency::Concurrent { max: Some(m) }) => {
            Some(CanonicalConcurrencySpec::Concurrent { max: m })
        }
        Some(DeclarativeConcurrency::Concurrent { max: None }) => {
            if allow_loss {
                report.dropped_fields.push(CanonicalFieldLoss {
                    field: "concurrency.max",
                    reason: "unbounded concurrency (max=None) not supported by CanonicalRouteSpec v2, dropped".to_string(),
                    target_version: camel_api::CANONICAL_CONTRACT_VERSION,
                });
                None
            } else {
                return Err(CamelError::RouteError(
                    "concurrent routes with unbounded max (max=None) cannot use the canonical path. Specify an explicit max or use the full DSL path.".into(),
                ));
            }
        }
        None => None,
    };

    let steps = route
        .steps
        .into_iter()
        .map(compile_declarative_step_to_canonical)
        .collect::<Result<Vec<_>, _>>()?;

    let spec = CanonicalRouteSpec {
        route_id: route.route_id,
        from: route.from,
        steps,
        circuit_breaker,
        auto_startup: Some(route.auto_startup),
        startup_order: Some(route.startup_order),
        concurrency,
        version: camel_api::CANONICAL_CONTRACT_VERSION,
    };
    spec.validate_contract()?;

    let loss_report = if report.is_empty() {
        None
    } else {
        Some(report)
    };
    Ok((spec, loss_report))
}

pub fn compile_canonical_route(
    spec: CanonicalRouteSpec,
    stream_cache_threshold: usize,
) -> Result<RouteDefinition, CamelError> {
    spec.validate_contract()?;
    let steps = compile_canonical_steps(spec.steps, stream_cache_threshold)?;

    let mut definition = RouteDefinition::new(spec.from, steps)
        .with_route_id(spec.route_id)
        .with_auto_startup(spec.auto_startup.unwrap_or(true));

    if let Some(order) = spec.startup_order {
        definition = definition.with_startup_order(order);
    }

    if let Some(concurrency) = spec.concurrency {
        definition = definition.with_concurrency(match concurrency {
            CanonicalConcurrencySpec::Concurrent { max } => {
                ConcurrencyModel::Concurrent { max: Some(max) }
            }
            // Sequential and any future variant default to sequential execution.
            _ => ConcurrencyModel::Sequential,
        });
    }

    if let Some(cb) = spec.circuit_breaker {
        let fallback = compile_canonical_steps(cb.fallback, stream_cache_threshold)?;
        let requirements = extension_requirements_of_steps(&fallback);
        definition = definition
            .with_circuit_breaker_fallback(fallback)
            .with_circuit_breaker(
                CircuitBreakerConfig::new()
                    .failure_threshold(cb.failure_threshold)
                    .open_duration(Duration::from_millis(cb.open_duration_ms)),
            )
            // The canonical fallback is built by this lowering, so the
            // sidecar's reset is followed by the declaration it walked to.
            .with_extension_requirements(requirements);
    }

    Ok(definition)
}

pub fn compile_canonical_step(
    step: CanonicalStepSpec,
    stream_cache_threshold: usize,
) -> Result<BuilderStep, CamelError> {
    compile_canonical_step_at(step, stream_cache_threshold, 0)
}

/// `block_depth` counts enclosing transacted blocks. The
/// `CanonicalStepSpec::Transacted` arm runs the ONE load walk
/// (`camel_core::transacted_walk`) only at depth 0, so a nested block surfaces
/// as the outer walk's `NestedBlock` structural rejection instead of being
/// validated as its own unit first (R3-2 precedence).
fn compile_canonical_step_at(
    step: CanonicalStepSpec,
    stream_cache_threshold: usize,
    block_depth: usize,
) -> Result<BuilderStep, CamelError> {
    match step {
        CanonicalStepSpec::To { uri } => {
            guard_static_destination("to", &uri)?;
            Ok(BuilderStep::To(uri))
        }
        CanonicalStepSpec::Log { message } => Ok(BuilderStep::Log {
            level: LogLevel::Info,
            message,
        }),
        CanonicalStepSpec::WireTap { uri } => {
            guard_static_destination("wire_tap", &uri)?;
            Ok(BuilderStep::WireTap { uri })
        }
        CanonicalStepSpec::Stop => Ok(BuilderStep::Stop),
        CanonicalStepSpec::Script { expression } => {
            Ok(BuilderStep::DeclarativeScript { expression })
        }
        CanonicalStepSpec::Delay {
            delay_ms,
            dynamic_header,
        } => Ok(BuilderStep::Delay {
            config: DelayConfig {
                delay_ms,
                dynamic_header,
                max_delay_ms: DEFAULT_MAX_DELAY_MS,
            },
        }),
        CanonicalStepSpec::Filter { predicate, steps } => Ok(BuilderStep::DeclarativeFilter {
            predicate,
            steps: compile_canonical_steps_at(steps, stream_cache_threshold, block_depth)?,
        }),
        CanonicalStepSpec::Choice { whens, otherwise } => {
            let mut compiled_whens = Vec::with_capacity(whens.len());
            for when in whens {
                compiled_whens.push(DeclarativeWhenStep {
                    predicate: when.predicate,
                    steps: compile_canonical_steps_at(
                        when.steps,
                        stream_cache_threshold,
                        block_depth,
                    )?,
                });
            }
            let compiled_otherwise = match otherwise {
                Some(steps) => Some(compile_canonical_steps_at(
                    steps,
                    stream_cache_threshold,
                    block_depth,
                )?),
                None => None,
            };
            Ok(BuilderStep::DeclarativeChoice {
                whens: compiled_whens,
                otherwise: compiled_otherwise,
            })
        }
        CanonicalStepSpec::Split {
            expression,
            aggregation,
            parallel,
            parallel_limit,
            trace_item_threshold,
            stop_on_exception,
            steps,
        } => compile_canonical_split_at(
            expression,
            aggregation,
            parallel,
            parallel_limit,
            trace_item_threshold,
            stop_on_exception,
            steps,
            stream_cache_threshold,
            block_depth,
        ),
        CanonicalStepSpec::Aggregate(config) => compile_canonical_aggregate(config),
        CanonicalStepSpec::Transacted(block) => {
            // Parse-seam fan-in (sqltrans-exec step 3): parse seams receive
            // raw text — no registry, no datasource catalog — so the ONE load
            // walk runs UNRESOLVED (structural + per-arm checks only;
            // ManagerMissing for canonical loads stays at the camel-core
            // route-add backstop, which resolves per-arm-first too, and the
            // dialect stage at the camel-core boundary, probe R2-3).
            // Depth-0 only: nested blocks are the outer walk's structural
            // rejection.
            let built = BuilderStep::Transacted {
                datasource: block.datasource,
                steps: compile_canonical_steps_at(
                    block.steps,
                    stream_cache_threshold,
                    block_depth + 1,
                )?,
            };
            if block_depth == 0 {
                camel_core::transacted_walk::walk_transacted_block_deferred_unresolved(&built)?;
            }
            Ok(built)
        }
        CanonicalStepSpec::Cache {
            repository,
            key,
            ttl,
            max_entry_bytes,
            coalesce_misses,
            on_miss,
        } => {
            let sub_steps =
                compile_canonical_steps_at(on_miss, stream_cache_threshold, block_depth)?;
            Ok(BuilderStep::Cache {
                repository,
                key: LanguageExpressionDef {
                    language: "simple".into(),
                    source: key,
                },
                ttl,
                max_entry_bytes,
                coalesce_misses: coalesce_misses.unwrap_or(false),
                on_miss: sub_steps,
            })
        }
        CanonicalStepSpec::CacheInvalidate {
            repository,
            key,
            key_prefix,
        } => Ok(BuilderStep::CacheInvalidate {
            repository,
            key: key.map(|k| LanguageExpressionDef {
                language: "simple".into(),
                source: k,
            }),
            key_prefix: key_prefix.map(|p| LanguageExpressionDef {
                language: "simple".into(),
                source: p,
            }),
        }),
        CanonicalStepSpec::CachePeekStale {
            repository,
            key,
            on_miss,
        } => Ok(BuilderStep::CachePeekStale {
            repository,
            key: LanguageExpressionDef {
                language: "simple".into(),
                source: key,
            },
            on_miss: camel_processor::PeekStaleMissPolicy::parse_on_miss(on_miss.as_deref())?,
        }),
        CanonicalStepSpec::CacheClear { repository } => Ok(BuilderStep::CacheClear { repository }),
        CanonicalStepSpec::CacheStats { repository } => Ok(BuilderStep::CacheStats { repository }),
        _ => Err(CamelError::RouteError(
            "unsupported canonical step".to_string(),
        )),
    }
}

fn compile_canonical_steps(
    steps: Vec<CanonicalStepSpec>,
    stream_cache_threshold: usize,
) -> Result<Vec<BuilderStep>, CamelError> {
    compile_canonical_steps_at(steps, stream_cache_threshold, 0)
}

fn compile_canonical_steps_at(
    steps: Vec<CanonicalStepSpec>,
    stream_cache_threshold: usize,
    block_depth: usize,
) -> Result<Vec<BuilderStep>, CamelError> {
    let compiled: Vec<BuilderStep> = steps
        .into_iter()
        .map(|step| compile_canonical_step_at(step, stream_cache_threshold, block_depth))
        .collect::<Result<_, _>>()?;
    // Route-level Managed scan (sql-managed-join task 4.1): a blockless
    // canonical route with a `transactionMode=Managed` endpoint fails
    // exactly like the declarative entry. Depth 0 only — block subtrees are
    // owned by the block walk, and the scan skips `BuilderStep::Transacted`.
    if block_depth == 0 {
        camel_core::transacted_walk::walk_managed_steps_outside_blocks(&compiled)?;
    }
    Ok(compiled)
}

#[allow(clippy::too_many_arguments)]
fn compile_canonical_split_at(
    expression: CanonicalSplitExpressionSpec,
    aggregation: CanonicalSplitAggregationSpec,
    parallel: bool,
    parallel_limit: Option<usize>,
    trace_item_threshold: Option<usize>,
    stop_on_exception: bool,
    steps: Vec<CanonicalStepSpec>,
    stream_cache_threshold: usize,
    block_depth: usize,
) -> Result<BuilderStep, CamelError> {
    let aggregation = match aggregation {
        CanonicalSplitAggregationSpec::LastWins => SplitAggregation::LastWins,
        CanonicalSplitAggregationSpec::CollectAll => SplitAggregation::CollectAll,
        CanonicalSplitAggregationSpec::Original => SplitAggregation::Original,
        _ => {
            return Err(CamelError::RouteError(
                "unsupported split aggregation".to_string(),
            ));
        }
    };
    let compiled_steps = compile_canonical_steps_at(steps, stream_cache_threshold, block_depth)?;
    match expression {
        CanonicalSplitExpressionSpec::BodyLines => {
            let config = SplitterConfig::new(split_body_lines())
                .aggregation(aggregation)
                .parallel(parallel)
                .stop_on_exception(stop_on_exception);
            let config = if let Some(limit) = parallel_limit {
                config.parallel_limit(limit)
            } else {
                config
            };
            let config = config
                .trace_item_threshold(trace_item_threshold.unwrap_or(DEFAULT_TRACE_ITEM_THRESHOLD));
            Ok(BuilderStep::Split {
                config,
                steps: compiled_steps,
            })
        }
        CanonicalSplitExpressionSpec::BodyJsonArray => {
            let config = SplitterConfig::new(split_body_json_array())
                .aggregation(aggregation)
                .parallel(parallel)
                .stop_on_exception(stop_on_exception);
            let config = if let Some(limit) = parallel_limit {
                config.parallel_limit(limit)
            } else {
                config
            };
            let config = config
                .trace_item_threshold(trace_item_threshold.unwrap_or(DEFAULT_TRACE_ITEM_THRESHOLD));
            Ok(BuilderStep::Split {
                config,
                steps: compiled_steps,
            })
        }
        CanonicalSplitExpressionSpec::Language(expression) => Ok(BuilderStep::DeclarativeSplit {
            expression,
            aggregation,
            parallel,
            parallel_limit,
            trace_item_threshold,
            stop_on_exception,
            steps: compiled_steps,
        }),
        CanonicalSplitExpressionSpec::Stream(stream_config) => {
            Ok(BuilderStep::DeclarativeStreamSplit {
                stream_config,
                aggregation,
                stop_on_exception,
                steps: compiled_steps,
            })
        }
        _ => Err(CamelError::RouteError(
            "unsupported split expression".to_string(),
        )),
    }
}

/// Shared correlation mapping for both aggregate lowering paths: an explicit
/// `correlation_key` expression wins over the header name.
fn aggregate_correlation(header: &str, correlation_key: Option<&str>) -> CorrelationStrategy {
    match correlation_key {
        Some(expr) => CorrelationStrategy::Expression {
            expr: expr.to_string(),
            language: "simple".to_string(),
        },
        None => CorrelationStrategy::HeaderName(header.to_string()),
    }
}

fn compile_canonical_aggregate(config: CanonicalAggregateSpec) -> Result<BuilderStep, CamelError> {
    let completion_size = config.completion_size.unwrap_or(1);
    let mut builder = AggregatorConfig::correlate_by(&config.header);

    match (config.completion_timeout_ms, completion_size) {
        (Some(timeout_ms), size) if timeout_ms > 0 && size > 1 => {
            builder = builder.complete_on_size_or_timeout(size, Duration::from_millis(timeout_ms));
        }
        (Some(timeout_ms), _) if timeout_ms > 0 => {
            builder = builder.complete_on_timeout(Duration::from_millis(timeout_ms));
        }
        (_, size) => {
            builder = builder.complete_when_size(size);
        }
    }

    builder = match config.strategy {
        CanonicalAggregateStrategySpec::CollectAll => {
            builder.strategy(AggregatorStrategy::CollectAll)
        }
        _ => {
            return Err(CamelError::RouteError(
                "unsupported aggregate strategy".to_string(),
            ));
        }
    };
    if let Some(max_buckets) = config.max_buckets {
        builder = builder.max_buckets(max_buckets);
    }
    if let Some(max_bucket_size) = config.max_bucket_size {
        builder = builder.max_bucket_size(max_bucket_size);
    }
    if let Some(ttl_ms) = config.bucket_ttl_ms {
        builder = builder.bucket_ttl(Duration::from_millis(ttl_ms));
    }
    if let Some(force) = config.force_completion_on_stop {
        builder = builder.force_completion_on_stop(force);
    }
    if let Some(discard) = config.discard_on_timeout {
        builder = builder.discard_on_timeout(discard);
    }

    let mut agg_config = builder.build()?;

    // When a completion_predicate is present, rebuild completion from the
    // explicitly-configured conditions (no default Size injection — predicate-
    // alone routes get Single(PredicateExpr)).
    if let Some(led) = config.completion_predicate.clone() {
        use camel_api::aggregator::{CompletionCondition, CompletionMode};
        let mut conds: Vec<CompletionCondition> = Vec::new();
        if let Some(n) = config.completion_size {
            conds.push(CompletionCondition::Size(n));
        }
        let timeout_ms = config.completion_timeout_ms.unwrap_or(0);
        if timeout_ms > 0 {
            conds.push(CompletionCondition::Timeout(Duration::from_millis(
                timeout_ms,
            )));
        }
        conds.push(CompletionCondition::PredicateExpr {
            expr: led.source,
            language: led.language,
        });
        agg_config.completion = match conds.as_slice() {
            [one] => CompletionMode::Single(one.clone()),
            _ => CompletionMode::Any(conds),
        };
    }

    agg_config.correlation =
        aggregate_correlation(&config.header, config.correlation_key.as_deref());

    Ok(BuilderStep::Aggregate { config: agg_config })
}

/// Test-only wrapper: the deferring default of
/// [`compile_error_handler_with`].
#[cfg(test)]
fn compile_error_handler(def: DeclarativeErrorHandler) -> Result<ErrorHandlerConfig, CamelError> {
    compile_error_handler_with(def, None).map(|(config, _)| config)
}

/// Apply a declarative redelivery policy to a policy builder.
fn apply_redelivery(
    builder: camel_api::error_handler::ExceptionPolicyBuilder,
    retry: &DeclarativeRedeliveryPolicy,
) -> camel_api::error_handler::ExceptionPolicyBuilder {
    let builder = builder.retry(retry.max_attempts);
    let builder = builder.with_backoff(
        Duration::from_millis(retry.initial_delay_ms),
        retry.multiplier,
        Duration::from_millis(retry.max_delay_ms),
    );
    if retry.jitter_factor > 0.0 {
        builder.with_jitter(retry.jitter_factor)
    } else {
        builder
    }
}

/// [`compile_error_handler`] with the manager-resolution seam: the
/// on_exceptions clause lowering reaches the same `BuilderStep::Transacted`
/// arm and walk as the route body, so the route entry threads the resolver
/// here too.
///
/// Also returns what the handler's extension points need from the host. The
/// policy matchers are closures built here from `code`/`kind`/`message_contains`
/// strings — pure code that only inspects the error. The `on_steps` pipelines
/// are composed into one opaque processor, so the walk cannot see them; their
/// claim is the union of the lowered processors' declarations, computed BEFORE
/// composition. An opaque processor (`BuilderStep::Processor`) is never marked
/// pure, so an unresolvable composition stays unknown.
fn compile_error_handler_with(
    def: DeclarativeErrorHandler,
    resolve_manager: ResolveManager<'_>,
) -> Result<(ErrorHandlerConfig, camel_api::HostRequirements), CamelError> {
    let mut extension_requirements = camel_api::HostRequirements::none();
    let mut config = if let Some(uri) = def.dead_letter_channel {
        ErrorHandlerConfig::dead_letter_channel(uri)
    } else {
        ErrorHandlerConfig::log_only()
    };

    if let Some(on_exceptions) = def.on_exceptions {
        for clause in on_exceptions {
            if clause.kind.is_none()
                && clause.message_contains.is_none()
                && clause.code.is_none()
                && clause.status_range.is_none()
            {
                return Err(CamelError::Config(
                    "error_handler.on_exceptions clause must set `code`, `kind`, \
                     `message_contains` or `status_range`"
                        .into(),
                ));
            }

            if let Some(ref kind) = clause.kind {
                ensure_known_exception_kind(kind)?;
            }

            let code = clause.code;
            let kind = clause.kind;
            let message_contains = clause.message_contains;
            let status_range = clause
                .status_range
                .as_deref()
                .map(parse_status_range)
                .transpose()?;
            let handled = clause.handled.unwrap_or(false);
            let continued = clause.continued.unwrap_or(false);

            if handled && continued {
                return Err(CamelError::Config(
                    "on_exceptions: handled=true and continued=true are mutually exclusive".into(),
                ));
            }

            let mut builder = config.on_exception(move |e| {
                // The policy predicate sees the bare primary: a
                // cleanup-context carry is transparent to code/kind/message
                // matching, exactly as if the primary had arrived unwrapped.
                let primary = e.primary();
                let code_ok = code.as_deref().is_none_or(
                    |expected| matches!(primary, CamelError::Business { code, .. } if code == expected),
                );
                let kind_ok = kind
                    .as_deref()
                    .is_none_or(|expected| exception_kind_matches(expected, primary));
                let message_ok = message_contains
                    .as_ref()
                    .is_none_or(|needle| primary.to_string().contains(needle));
                let status_ok = status_range.is_none_or(|(lo, hi)| {
                    matches!(
                        primary,
                        CamelError::HttpOperationFailed { status_code, .. }
                            if lo <= *status_code && *status_code <= hi
                    )
                });
                code_ok && kind_ok && message_ok && status_ok
            });

            // Clause retry overrides the route default entirely; an omitting
            // clause inherits it. No field-wise merge.
            let effective_retry = clause.retry.as_ref().or(def.retry.as_ref());
            if let Some(retry) = effective_retry {
                builder = apply_redelivery(builder, retry);
            }

            if let Some(uri) = clause.handled_by {
                builder = builder.handled_by(uri);
            }

            let has_steps = !clause.steps.is_empty();
            if has_steps {
                let compiled_steps = compile_declarative_steps(clause.steps, 0, resolve_manager)?;
                // A transacted block cannot run inline: the filter below keeps
                // only pre-built processor steps (`Processor` and
                // `Classified`), so without this scan the block would be
                // dropped silently at load. The scan runs on the COMPILED
                // steps, so a per-arm rejection inside the block (e.g.
                // `TransactionControlSql`) still wins first.
                // On the resolver test seam (`compile_declarative_route_with`) a
                // clean block fails `ManagerMissing` before this scan runs — the
                // frozen precedence — while production parse entries pass `None`,
                // so this scan is the clause's only guard there.
                if lowered_steps_contain_transacted(&compiled_steps) {
                    return Err(CamelError::RouteError(
                        "error_handler.on_exceptions: a transacted block is not supported \
                         inline — use handled_by instead"
                            .into(),
                    ));
                }
                if lowered_steps_contain_to(&compiled_steps) {
                    return Err(CamelError::RouteError(
                        "error_handler.on_exceptions: a `to:` step is not supported inline \
                         — use handled_by instead"
                            .into(),
                    ));
                }
                let total = compiled_steps.len();
                // The composed pipeline is opaque to the route walk, so its
                // claim is computed here, from the lowered processors, BEFORE
                // composition. A classified lowering carries its declaration;
                // an opaque processor cannot be vouched for and stays unknown.
                let mut step_requirements = camel_api::HostRequirements::none();
                let processors: Vec<camel_api::BoxProcessor> = compiled_steps
                    .into_iter()
                    .filter_map(|step| match step {
                        camel_core::route::BuilderStep::Processor(op) => {
                            step_requirements = camel_api::HostRequirements::unknown();
                            Some(op.0)
                        }
                        // A classified lowering is a built-in processor too:
                        // the inline pipeline keeps it and drops only the
                        // declaration, exactly like the opaque form.
                        camel_core::route::BuilderStep::Classified(cp) => {
                            step_requirements = step_requirements.union(cp.requirements());
                            Some(cp.into_inner())
                        }
                        _ => None,
                    })
                    .collect();
                extension_requirements = extension_requirements.union(&step_requirements);
                let filtered = total - processors.len();
                if filtered > 0 {
                    tracing::warn!(
                        filtered,
                        total,
                        "on_exceptions: {filtered}/{total} steps require registry resolution \
                         and are not supported inline — use handled_by instead"
                    );
                }
                if processors.is_empty() {
                    if handled {
                        return Err(CamelError::RouteError(
                            "error_handler.on_exceptions: handled=true but no executable steps remain \
                             (all steps require registry resolution — use handled_by instead)"
                                .to_string(),
                        ));
                    }
                    tracing::warn!(
                        total,
                        "on_exceptions: all {total} steps require registry resolution and \
                         cannot be executed inline — use handled_by instead"
                    );
                } else {
                    builder = builder.on_steps(compose_pipeline(
                        processors
                            .into_iter()
                            .map(|p| CompiledStep::Process {
                                kind_hint: SpanKindHint::Internal,
                                processor: p,
                                body_contract: None,
                                lifecycle: None,
                                label: None,
                                to_uri: None,
                            })
                            .collect(),
                        PipelineRuntimeCtx::compile_time(),
                    ));
                }
            }
            // Boolean precedence: continued=true → Continued; else handled=true → Handled; else Propagate
            if continued {
                builder = builder.continued(true);
            } else if handled {
                builder = builder.handled(true);
            }

            config = builder.build();
        }
    }

    // Catch-all fallback appended LAST so authored clauses keep
    // first-match-wins; unmatched errors get the route policy.
    if let Some(retry) = def.retry {
        let builder = config.on_exception(|_e| true);
        config = apply_redelivery(builder, &retry).build();
    }

    // Copy the declarative flag once after all policy branches.
    config.use_original_message = def.use_original_message;
    Ok((config, extension_requirements))
}

/// Whether any step in `steps` is a transacted block, at any depth.
///
/// Mirrors `camel_core::transacted_walk`'s walker style: the container
/// enumeration lives in [`lowered_child_steps`], so every variant that can
/// own a nested subtree contributes its children and leaf variants fall
/// through to `false`.
fn lowered_steps_contain_transacted(steps: &[BuilderStep]) -> bool {
    steps.iter().any(|step| {
        matches!(step, BuilderStep::Transacted { .. })
            || lowered_child_steps(step)
                .iter()
                .any(|child| lowered_steps_contain_transacted(child))
    })
}

/// Whether any step in `steps` is a destination `to:` hop, at any depth.
///
/// `BuilderStep::To` is an endpoint-URI routing step: it cannot be
/// composed into the inline exception pipeline (rc-bh0ct). Mirrors
/// `lowered_steps_contain_transacted`: the container enumeration lives in
/// [`lowered_child_steps`], recursion at any depth.
fn lowered_steps_contain_to(steps: &[BuilderStep]) -> bool {
    steps.iter().any(|step| {
        matches!(step, BuilderStep::To(_))
            || lowered_child_steps(step)
                .iter()
                .any(|child| lowered_steps_contain_to(child))
    })
}

/// The nested sub-pipelines a step owns, if any.
///
/// Enumerates today's container variants, mirroring
/// `camel_core::transacted_walk::child_steps`; the `_` arm covers leaves —
/// extend both walkers when a container variant is added.
fn lowered_child_steps(step: &BuilderStep) -> Vec<&[BuilderStep]> {
    match step {
        BuilderStep::DeclarativeFilter { steps, .. }
        | BuilderStep::Filter { steps, .. }
        | BuilderStep::DeclarativeSplit { steps, .. }
        | BuilderStep::DeclarativeStreamSplit { steps, .. }
        | BuilderStep::StreamSplit { steps, .. }
        | BuilderStep::Split { steps, .. }
        | BuilderStep::Multicast { steps, .. }
        | BuilderStep::Throttle { steps, .. }
        | BuilderStep::LoadBalance { steps, .. }
        | BuilderStep::Loop { steps, .. }
        | BuilderStep::DeclarativeLoop { steps, .. }
        | BuilderStep::IdempotentConsumer { steps, .. }
        | BuilderStep::Layered { steps, .. } => vec![steps.as_slice()],
        BuilderStep::DeclarativeChoice { whens, otherwise } => {
            let mut children: Vec<&[BuilderStep]> = Vec::new();
            for when in whens {
                children.push(when.steps.as_slice());
            }
            if let Some(otherwise) = otherwise {
                children.push(otherwise.as_slice());
            }
            children
        }
        BuilderStep::Choice { whens, otherwise } => {
            let mut children: Vec<&[BuilderStep]> = Vec::new();
            for when in whens {
                children.push(when.steps.as_slice());
            }
            if let Some(otherwise) = otherwise {
                children.push(otherwise.as_slice());
            }
            children
        }
        BuilderStep::Cache { on_miss, .. } => vec![on_miss.as_slice()],
        BuilderStep::DeclarativeDoTry {
            try_steps,
            catch,
            finally,
        } => {
            let mut children: Vec<&[BuilderStep]> = vec![try_steps.as_slice()];
            for clause in catch {
                children.push(clause.steps.as_slice());
            }
            if let Some(finally) = finally {
                children.push(finally.steps.as_slice());
            }
            children
        }
        BuilderStep::DoTry {
            try_steps,
            catches,
            finally,
        } => {
            let mut children: Vec<&[BuilderStep]> = vec![try_steps.as_slice()];
            for clause in catches {
                children.push(clause.steps.as_slice());
            }
            if let Some(finally) = finally {
                children.push(finally.steps.as_slice());
            }
            children
        }
        _ => Vec::new(),
    }
}

fn ensure_known_exception_kind(kind: &str) -> Result<(), CamelError> {
    // `"*"` is a reserved wildcard token matching every CamelError variant
    // (mirrors doTry's CatchMatcher wildcard).
    if kind == "*" {
        return Ok(());
    }
    if supported_exception_kinds().contains(&kind) {
        Ok(())
    } else {
        Err(CamelError::Config(format!(
            "unknown exception kind '{kind}'. supported kinds: {}",
            supported_exception_kinds().join(", ")
        )))
    }
}

/// Kind vocabulary accepted by `error_handler.on_exceptions` clauses.
///
/// Intentionally unmatchable (rejected as unknown kinds, rc-5u8co): the
/// startup fail-fast variants plus audited control-plane-only raises
/// (`TemplateReload`) — they abort route compilation/creation or never
/// reach the route error handler, so an `on_exceptions` clause could never
/// fire for them. `STARTUP_UNMATCHABLE_VARIANTS` (in the test module below)
/// is the full inventory of that set; this function's vocabulary is its
/// complement, minus the sets described next.
///
/// `InvalidUri` is deliberately NOT in the startup-unmatchable set: besides
/// the startup-window URI/parameter parse sites (camel-endpoint `uri.rs`
/// `parse_uri` internals, generated parameter parsers in
/// `camel-endpoint-macros`, component `from_uri`/config parse,
/// `create_consumer` fail-fasts), it has a runtime raise path: the Redis
/// component rejects a producer-side `command=XREADGROUP` endpoint with
/// `CamelError::InvalidUri` on the first exchange, after connection
/// checkout, and it propagates unchanged to the route error handler
/// (`camel-component-redis/src/executor.rs:362`, retry passthrough
/// `executor.rs:996-998`, producer propagation `producer.rs:317-318`;
/// pinned by the `camel-component-redis`
/// `producer_xreadgroup_rejection_raises_invalid_uri_at_runtime` test).
/// The public `Processor` contract (`camel-api/src/processor.rs`) permits
/// any producer to surface `CamelError` variants per exchange, so Redis is
/// the audited built-in example, not an exclusive source. `EndpointUri`
/// stays unmatchable because its raises are construction/merge-time only
/// (YAML parse duplicate-key, canonical-URI merge at route assembly).
/// `TemplateReload` is excluded (audited rc-u5wt1): no BUILT-IN route error
/// handler receives it as `TemplateReload`. Its surviving raise sites are
/// control-plane — endpoint creation (`camel-template/src/component.rs:103`
/// limits resolve), the route-start lifecycle build
/// (`camel-template/src/lifecycle.rs:85-109`: `root.rs:74,79,146` entry
/// resolve, then `open_root`/`build_snapshot`/`TemplateSet::compile`
/// `.map_err(CamelError::from)`), and registry reload via the
/// `ReloadTemplates` lifecycle-command path
/// (`camel-component-api/src/template_reload.rs:237,249` through the
/// runtime-bus intercept `runtime_bus.rs:286-303`, also fed by the
/// hot-reload watcher `reload_watcher.rs:412`, whose `bounded_dispatch`
/// timeout at `reload_watcher.rs:612-624` is logged and continues). The
/// per-exchange render path deliberately maps `TemplateReloadError::Render`
/// to `CamelError::ProcessorError` (`camel-template/src/producer.rs:162`,
/// pinned by `producer_leaves_body_on_render_error`); exchange-time
/// dynamic-endpoint creation drops the construction error
/// (`endpoint_resolver_factory.rs:46-59`) and WASM host endpoint creation
/// translates it (`host_functions.rs:115-120,191-196`) rather than
/// delivering it. Custom processors may surface any variant per the public
/// `Processor` contract, so the claim is scoped to built-in paths. This
/// classification satisfies the canon inventory rule
/// (`openspec/specs/dsl/spec.md` "on_exceptions exception-kind vocabulary
/// coverage"; scenario "intentionally unmatchable kinds stay rejected" pins
/// this kind as rejected).
/// `Transaction` was promoted into the vocabulary by sqltrans-exec step 3:
/// the kind value is decided (`CamelError::Transaction`, any
/// `TransactionError` variant); its runtime raise path lands with the
/// session runtime (S2b), which does not reopen the kind decision.
///
/// `WithCleanup` is a transparent wrapper, not a matchable kind: it carries
/// cleanup context over a primary failure, and handlers always match the
/// primary (`CamelError::primary()`), never the wrapper.
fn supported_exception_kinds() -> Vec<&'static str> {
    vec![
        "ComponentNotFound",
        "EndpointCreationFailed",
        "ProcessorError",
        "TypeConversionFailed",
        "InvalidUri",
        "ChannelClosed",
        "RouteError",
        "Io",
        "DeadLetterChannelFailed",
        "CircuitOpen",
        "HttpOperationFailed",
        "ConsumerStopping",
        "Config",
        "AlreadyConsumed",
        "StreamLimitExceeded",
        "Unauthenticated",
        "Unauthorized",
        "AuthProviderUnavailable",
        "UnsupportedMediaType",
        "NotAcceptable",
        "ProcessorErrorWithSource",
        "ValidationError",
        "ExpressionFailed",
        "Business",
        "Transaction",
    ]
}

fn parse_status_range(raw: &str) -> Result<(u16, u16), CamelError> {
    let invalid = || {
        CamelError::RouteError(format!(
            "error_handler.on_exceptions: invalid `status_range` {:?}: expected \"LO-HI\" \
             inclusive (for example \"400-499\") or a single status \"503\", bounds 100-599",
            raw
        ))
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid());
    }
    let parse_bound = |part: &str| -> Result<u16, CamelError> {
        let part = part.trim();
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        part.parse::<u16>().map_err(|_| invalid())
    };
    let parts: Vec<&str> = trimmed.split('-').collect();
    let (lo, hi) = match parts.as_slice() {
        [single] => {
            let value = parse_bound(single)?;
            (value, value)
        }
        [lo, hi] => (parse_bound(lo)?, parse_bound(hi)?),
        _ => return Err(invalid()),
    };
    if lo > hi || !(100..=599).contains(&lo) || !(100..=599).contains(&hi) {
        return Err(invalid());
    }
    Ok((lo, hi))
}

fn exception_kind_matches(kind: &str, err: &CamelError) -> bool {
    // A cleanup-context carry is transparent to structural matching: handlers
    // match the primary, never the wrapper. The `"*"` wildcard stays identical
    // (it matches every error, carry or bare).
    let err = err.primary();
    match kind {
        // Reserved wildcard token: matches every CamelError variant.
        "*" => true,
        "ComponentNotFound" => matches!(err, CamelError::ComponentNotFound(_)),
        // sedamatch dsl delta: the "EndpointCreationFailed" kind value
        // denotes the endpoint-creation failure family — both variants are
        // grouped under it. Intentional exception to the variant-exact
        // ProcessorErrorWithSource precedent: no distinct kind value exists
        // for the source-carrying variant.
        "EndpointCreationFailed" => matches!(
            err,
            CamelError::EndpointCreationFailed(_)
                | CamelError::EndpointCreationFailedWithSource(..)
        ),
        "ProcessorError" => matches!(err, CamelError::ProcessorError(_)),
        "TypeConversionFailed" => matches!(err, CamelError::TypeConversionFailed(_)),
        "InvalidUri" => matches!(err, CamelError::InvalidUri(_)),
        "ChannelClosed" => matches!(err, CamelError::ChannelClosed),
        "RouteError" => matches!(err, CamelError::RouteError(_)),
        "Io" => matches!(err, CamelError::Io(_)),
        "DeadLetterChannelFailed" => matches!(err, CamelError::DeadLetterChannelFailed(_)),
        "CircuitOpen" => matches!(err, CamelError::CircuitOpen(_)),
        "HttpOperationFailed" => matches!(err, CamelError::HttpOperationFailed { .. }),
        // "Stopped" arm REMOVED (ADR-0024 + user directive 2026-06-20):
        // Stop EIP no longer produces an error at the top-level (CompiledStep::Stop
        // → PipelineOutcome::Stopped → Ok(ex)). Sub-pipeline Stop propagates via
        // Err(Stopped) but is bypassed in run_steps before reaching the handler.
        // So onException: [Stopped] would never fire — arm removed.
        "ConsumerStopping" => matches!(err, CamelError::ConsumerStopping),
        "Config" => matches!(err, CamelError::Config(_)),
        "AlreadyConsumed" => matches!(err, CamelError::AlreadyConsumed),
        "StreamLimitExceeded" => matches!(err, CamelError::StreamLimitExceeded(_)),
        // HTTP-relevant kinds (rc-fu1of): raised in-pipeline by validation
        // processors and auth checks. Pre-pipeline HTTP auth denials bypass
        // the route handler entirely, so these arms only fire for errors
        // raised inside the route body.
        "Unauthenticated" => matches!(err, CamelError::Unauthenticated(_)),
        "Unauthorized" => matches!(err, CamelError::Unauthorized(_)),
        // rc-2vm2y: auth-family sibling of the above; ws/gRPC transports
        // map it to 503/UNAVAILABLE. Distinct from ProcessorError despite
        // the variant_name() alias (spec §5.4) — matching is structural.
        "AuthProviderUnavailable" => matches!(err, CamelError::AuthProviderUnavailable(_)),
        // rc-5u8co: media negotiation gate raises these in-pipeline
        // (media.rs:209 UnsupportedMediaType, media.rs:241 NotAcceptable)
        // and they reach the route error handler — 415/406-class respectively.
        "UnsupportedMediaType" => matches!(err, CamelError::UnsupportedMediaType { .. }),
        "NotAcceptable" => matches!(err, CamelError::NotAcceptable { .. }),
        // rc-5u8co: raised in-pipeline by source-carrying producers (bean,
        // exec, surrealdb). Own kind per the rc-2vm2y alias-distinction
        // precedent: variant_name() aliases it to "ProcessorError" but
        // on_exceptions matching is structural.
        "ProcessorErrorWithSource" => {
            matches!(err, CamelError::ProcessorErrorWithSource(_, _))
        }
        "ValidationError" => matches!(err, CamelError::ValidationError(_)),
        // Language-expression evaluation failure (language-value-boundary):
        // raised in-pipeline by carriers, so catch/on_exceptions can match it.
        "ExpressionFailed" => matches!(err, CamelError::ExpressionFailed { .. }),
        // Business (domain) failures are raised in-pipeline by the `throw` step
        // and classified components, so they are matchable under their own
        // kind value.
        "Business" => matches!(err, CamelError::Business { .. }),
        // sqltrans-exec step 3: every `TransactionError` variant matches the
        // "Transaction" kind — load rejections today, the session-runtime
        // variants (S2b) later; the family is one handler-matchable kind.
        "Transaction" => matches!(err, CamelError::Transaction(_)),
        _ => false,
    }
}

fn compile_circuit_breaker(def: DeclarativeCircuitBreaker) -> CircuitBreakerConfig {
    CircuitBreakerConfig::new()
        .failure_threshold(def.failure_threshold)
        .open_duration(Duration::from_millis(def.open_duration_ms))
}

fn compile_declarative_steps(
    steps: Vec<DeclarativeStep>,
    stream_cache_threshold: usize,
    resolve_manager: ResolveManager<'_>,
) -> Result<Vec<BuilderStep>, CamelError> {
    steps
        .into_iter()
        .map(|step| {
            compile_declarative_step_with_threshold(step, stream_cache_threshold, resolve_manager)
        })
        .collect()
}

pub fn compile_declarative_step(step: DeclarativeStep) -> Result<BuilderStep, CamelError> {
    compile_declarative_step_with_threshold(
        step,
        camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD,
        None,
    )
}

/// Reject non-null config on protobuf-format steps.
fn reject_protobuf_config(config: &Option<serde_json::Value>) -> Result<(), CamelError> {
    if let Some(cfg) = config
        && !cfg.is_null()
    {
        return Err(CamelError::RouteError(
            "protobuf data format does not support 'config'".into(),
        ));
    }
    Ok(())
}

fn compile_declarative_step_with_threshold(
    step: DeclarativeStep,
    stream_cache_threshold: usize,
    resolve_manager: ResolveManager<'_>,
) -> Result<BuilderStep, CamelError> {
    match step {
        DeclarativeStep::To(ToStepDef { uri }) => Ok(BuilderStep::To(uri)),
        DeclarativeStep::WireTap(WireTapStepDef { uri }) => Ok(BuilderStep::WireTap { uri }),
        DeclarativeStep::Log(LogStepDef { message, level }) => {
            let compiled_level = compile_log_level(level);
            match message {
                ValueSourceDef::Literal(v) => {
                    let s = match v {
                        serde_json::Value::String(s) => s,
                        other => other.to_string(),
                    };
                    Ok(BuilderStep::Classified(
                        camel_api::ClassifiedProcessor::pure(camel_api::BoxProcessor::new(
                            camel_processor::LogProcessor::new(compiled_level, s),
                        )),
                    ))
                }
                ValueSourceDef::Expression(_) => Ok(BuilderStep::DeclarativeLog {
                    level: compiled_level,
                    message,
                }),
                _ => Err(CamelError::RouteError(
                    "unsupported log message source".to_string(),
                )),
            }
        }
        DeclarativeStep::SetHeader(SetHeaderStepDef { key, value }) => {
            compile_set_header_step(key, value)
        }
        DeclarativeStep::SetHeaderIfAbsent(SetHeaderStepDef { key, value }) => {
            compile_set_header_if_absent_step(key, value)
        }
        DeclarativeStep::Throw(ThrowStepDef {
            code,
            kind,
            message,
            data,
        }) => compile_throw_step(code, kind, message, data),
        DeclarativeStep::ContentNegotiation(def) => {
            let contract = crate::media::parse_contract(&def.consumes, &def.produces);
            let ct_enabled = def.check_content_type;
            let check = std::sync::Arc::new(move |ct: Option<&str>, acc: Option<&str>| {
                crate::media::check_request(if ct_enabled { ct } else { None }, acc, &contract)
            });
            Ok(BuilderStep::Classified(
                camel_api::ClassifiedProcessor::pure(camel_api::BoxProcessor::new(
                    camel_processor::ContentNegotiationProcessor::new(check),
                )),
            ))
        }
        DeclarativeStep::RemoveHeader(RemoveHeaderStepDef { key }) => {
            Ok(BuilderStep::DeclarativeRemoveHeader { key })
        }
        DeclarativeStep::SetProperty(SetPropertyStepDef { key, value }) => {
            compile_set_property_step(key, value)
        }
        DeclarativeStep::SetBody(SetBodyStepDef { value }) => compile_set_body_step(value),
        DeclarativeStep::Script(ScriptStepDef { expression }) => {
            Ok(BuilderStep::DeclarativeScript { expression })
        }
        DeclarativeStep::StreamCache(def) => {
            let config = stream_cache_config(def.threshold, stream_cache_threshold);
            Ok(BuilderStep::Classified(
                camel_api::ClassifiedProcessor::pure(camel_api::BoxProcessor::new(
                    StreamCacheService::new(camel_api::IdentityProcessor, config),
                )),
            ))
        }
        DeclarativeStep::Stop => Ok(BuilderStep::Stop),
        DeclarativeStep::Filter(def) => compile_filter_step(
            def.predicate,
            def.steps,
            stream_cache_threshold,
            resolve_manager,
        ),
        DeclarativeStep::Function(FunctionStepDef {
            runtime,
            source,
            timeout_ms,
        }) => {
            let timeout_ms = timeout_ms.unwrap_or(DEFAULT_FUNCTION_TIMEOUT_MS);
            let definition = camel_api::FunctionDefinition {
                id: camel_api::FunctionId::compute(&runtime, &source, timeout_ms),
                runtime,
                source,
                timeout_ms,
                route_id: None,
                step_index: None,
            };
            Ok(BuilderStep::DeclarativeFunction { definition })
        }
        DeclarativeStep::Choice(ChoiceStepDef { whens, otherwise }) => {
            let mut compiled_whens = Vec::with_capacity(whens.len());
            for when in whens {
                let predicate = when.predicate;
                let steps =
                    compile_declarative_steps(when.steps, stream_cache_threshold, resolve_manager)?;
                compiled_whens.push(DeclarativeWhenStep { predicate, steps });
            }

            let compiled_otherwise = match otherwise {
                Some(steps) => Some(compile_declarative_steps(
                    steps,
                    stream_cache_threshold,
                    resolve_manager,
                )?),
                None => None,
            };

            Ok(BuilderStep::DeclarativeChoice {
                whens: compiled_whens,
                otherwise: compiled_otherwise,
            })
        }
        DeclarativeStep::Split(def) => {
            compile_split_step(def, stream_cache_threshold, resolve_manager)
        }
        DeclarativeStep::Aggregate(def) => compile_aggregate_step(def),
        DeclarativeStep::Throttle(ThrottleStepDef {
            max_requests,
            period_ms,
            strategy,
            steps,
        }) => {
            let strategy = match strategy {
                ThrottleStrategyDef::Delay => ThrottleStrategy::Delay,
                ThrottleStrategyDef::Reject => ThrottleStrategy::Reject,
                ThrottleStrategyDef::Drop => ThrottleStrategy::Drop,
            };
            let config = ThrottlerConfig::new(max_requests, Duration::from_millis(period_ms))
                .strategy(strategy);
            let compiled_steps =
                compile_declarative_steps(steps, stream_cache_threshold, resolve_manager)?;
            Ok(BuilderStep::Throttle {
                config,
                steps: compiled_steps,
            })
        }
        DeclarativeStep::LoadBalance(LoadBalanceStepDef { strategy, steps }) => {
            let compiled_steps =
                compile_declarative_steps(steps, stream_cache_threshold, resolve_manager)?;
            let strategy = match strategy {
                LoadBalanceStrategyDef::RoundRobin => LoadBalanceStrategy::RoundRobin,
                LoadBalanceStrategyDef::Random => LoadBalanceStrategy::Random,
                LoadBalanceStrategyDef::Failover => LoadBalanceStrategy::Failover,
                LoadBalanceStrategyDef::Weighted { distribution_ratio } => {
                    let weights: Vec<u32> = distribution_ratio
                        .split(',')
                        .map(|s| s.trim().parse::<u32>())
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| {
                            CamelError::RouteError(format!(
                                "weighted distribution_ratio contains invalid value: {e}"
                            ))
                        })?;
                    if weights.len() != compiled_steps.len() {
                        return Err(CamelError::RouteError(format!(
                            "weighted distribution_ratio has {} weights but {} steps",
                            weights.len(),
                            compiled_steps.len()
                        )));
                    }
                    let weighted: Vec<(String, u32)> = weights
                        .into_iter()
                        .enumerate()
                        .map(|(i, w)| (format!("endpoint-{i}"), w))
                        .collect();
                    LoadBalanceStrategy::Weighted(weighted)
                }
            };
            let config = LoadBalancerConfig { strategy };
            Ok(BuilderStep::LoadBalance {
                config,
                steps: compiled_steps,
            })
        }
        DeclarativeStep::Multicast(def) => {
            compile_multicast_step(def, stream_cache_threshold, resolve_manager)
        }
        DeclarativeStep::Transacted(def) => {
            // Parse-seam fan-in (sqltrans-exec step 3): the ONE load walk runs
            // deferred on the lowered block with the resolver threaded from
            // the load entry (production: `None` — the manager gate defers to
            // route build) — structural → per-arm → manager IN ONE VISITOR,
            // the frozen walk precedence. The S1 AST gate no longer resolves
            // managers: a per-arm rejection (transaction-control text, runtime
            // SQL source) must not be masked by `ManagerMissing`. Depth
            // gating dependency:
            // this arm walks at EVERY depth (no depth tracking here), which
            // is sound only because the S1 gate rejects nested blocks first —
            // a nested block can never reach the lowered walk on a route load
            // today; that property is load-bearing, keep it when S1 changes.
            let built = BuilderStep::Transacted {
                datasource: def.datasource,
                steps: compile_declarative_steps(
                    def.steps,
                    stream_cache_threshold,
                    resolve_manager,
                )?,
            };
            camel_core::transacted_walk::walk_transacted_block_deferred(&built, resolve_manager)?;
            Ok(built)
        }
        DeclarativeStep::DynamicRouter(DynamicRouterStepDef {
            expression,
            uri_delimiter,
            cache_size,
            ignore_invalid_endpoints,
            max_iterations,
        }) => Ok(BuilderStep::DeclarativeDynamicRouter {
            expression,
            uri_delimiter,
            cache_size,
            ignore_invalid_endpoints,
            max_iterations,
        }),
        DeclarativeStep::RoutingSlip(RoutingSlipStepDef {
            expression,
            uri_delimiter,
            cache_size,
            ignore_invalid_endpoints,
            max_hops,
        }) => Ok(BuilderStep::DeclarativeRoutingSlip {
            expression,
            uri_delimiter,
            cache_size,
            ignore_invalid_endpoints,
            max_hops,
        }),
        DeclarativeStep::RecipientList(RecipientListStepDef {
            expression,
            delimiter,
            parallel,
            parallel_limit,
            stop_on_exception,
            aggregation,
        }) => {
            let agg_str = match aggregation {
                MulticastAggregationDef::LastWins => "last_wins".to_string(),
                MulticastAggregationDef::CollectAll => "collect_all".to_string(),
                MulticastAggregationDef::Original => "original".to_string(),
            };
            Ok(BuilderStep::DeclarativeRecipientList {
                expression,
                delimiter,
                parallel,
                parallel_limit,
                stop_on_exception,
                aggregation: agg_str,
            })
        }
        DeclarativeStep::ConvertBodyTo(def) => {
            let target = match def {
                BodyTypeDef::Text => BodyType::Text,
                BodyTypeDef::Json => BodyType::Json,
                BodyTypeDef::Bytes => BodyType::Bytes,
                BodyTypeDef::Xml => BodyType::Xml,
                BodyTypeDef::Empty => BodyType::Empty,
            };
            Ok(BuilderStep::Classified(
                camel_api::ClassifiedProcessor::pure(camel_api::BoxProcessor::new(
                    StreamCacheService::new(
                        ConvertBodyTo::new(IdentityProcessor, target),
                        camel_api::stream_cache::StreamCacheConfig::new(stream_cache_threshold),
                    ),
                )),
            ))
        }
        DeclarativeStep::Bean(BeanStepDef { name, method }) => {
            Ok(BuilderStep::Bean { name, method })
        }
        DeclarativeStep::Marshal(DataFormatDef {
            format: _,
            schema: Some(_),
            ..
        })
        | DeclarativeStep::ResponseMarshal(DataFormatDef {
            format: _,
            schema: Some(_),
            ..
        }) => {
            // `schema` is meaningful only for Unmarshal — Marshal serialises a
            // body to the wire format, it never validates input. Reject
            // construct-then-discard silently; tell the author where the field
            // belongs.
            Err(CamelError::RouteError(
                "marshal step does not support 'schema' — use 'unmarshal' for request validation"
                    .to_string(),
            ))
        }
        DeclarativeStep::Marshal(DataFormatDef {
            format,
            schema: None,
            config,
            request_borne: _,
        }) => {
            let df = resolve_marshal_data_format(&format, &config)?;
            Ok(BuilderStep::Processor(camel_api::OpaqueProcessor(
                camel_api::BoxProcessor::new(MarshalService::new(camel_api::IdentityProcessor, df)),
            )))
        }
        DeclarativeStep::ResponseMarshal(DataFormatDef {
            format,
            schema: None,
            config,
            request_borne: _,
        }) => {
            let df = resolve_marshal_data_format(&format, &config)?;
            Ok(BuilderStep::Processor(camel_api::OpaqueProcessor(
                camel_api::BoxProcessor::new(MarshalService::for_response(
                    camel_api::IdentityProcessor,
                    df,
                )),
            )))
        }
        DeclarativeStep::Unmarshal(DataFormatDef {
            format,
            schema,
            config,
            request_borne,
        }) => {
            let df = if format.strip_prefix("protobuf:").is_some() {
                reject_protobuf_config(&config)?;
                #[cfg(feature = "protobuf")]
                {
                    let rest = format.strip_prefix("protobuf:").expect("checked prefix"); // allow-unwrap
                    resolve_protobuf_dataformat(rest)?
                }
                #[cfg(not(feature = "protobuf"))]
                {
                    return Err(CamelError::RouteError(
                        "protobuf data format requires the 'protobuf' feature flag".to_string(),
                    ));
                }
            } else {
                builtin_data_format_with_config(&format, config.as_ref().unwrap_or(&serde_json::Value::Null))?
                    .ok_or_else(|| CamelError::Config(format!(
                        "unknown data format: '{format}'. Expected: json, xml, zip, protobuf:<path>#<Message>"
                    )))?
            };
            // When a JSON Schema is attached (REST DSL `request_schema`),
            // wrap the unmarshal service with a JsonSchemaValidateService so
            // mismatches surface as CamelError::ValidationError → 400 Bad
            // Request. The chain is:
            //   StreamCacheService(UnmarshalService(
            //     JsonSchemaValidateService(IdentityProcessor, schema), df))
            // — unmarshal runs first (raw text → Body::Json), then validate.
            //
            // A request-borne binding step (REST lowering, ADR-0096) uses
            // `UnmarshalService::for_request_binding`: a format conversion
            // failure is reclassified to ValidationError (400) because the
            // failing input is by definition the client request. The
            // schema-wrap and stream-cache layering are identical.
            let inner: BoxProcessor = if let Some(schema) = schema {
                let validator = JsonSchemaValidateService::new(IdentityProcessor, &schema)?;
                let unmarshal = if request_borne {
                    UnmarshalService::for_request_binding(validator, df)
                } else {
                    UnmarshalService::new(validator, df)
                };
                BoxProcessor::new(StreamCacheService::new(
                    unmarshal,
                    camel_api::stream_cache::StreamCacheConfig::new(stream_cache_threshold),
                ))
            } else {
                let unmarshal = if request_borne {
                    UnmarshalService::for_request_binding(IdentityProcessor, df)
                } else {
                    UnmarshalService::new(IdentityProcessor, df)
                };
                BoxProcessor::new(StreamCacheService::new(
                    unmarshal,
                    camel_api::stream_cache::StreamCacheConfig::new(stream_cache_threshold),
                ))
            };
            Ok(BuilderStep::Processor(camel_api::OpaqueProcessor(inner)))
        }
        DeclarativeStep::Delay(DelayStepDef {
            delay_ms,
            dynamic_header,
        }) => {
            let config = DelayConfig::new(delay_ms);
            let config = match dynamic_header {
                Some(h) => config.with_dynamic_header(h),
                None => config,
            };
            Ok(BuilderStep::Delay { config })
        }
        DeclarativeStep::Validate(def) => Ok(BuilderStep::Validate {
            predicate: def.predicate,
        }),
        DeclarativeStep::IdempotentConsumer(def) => {
            compile_idempotent_consumer_step(def, stream_cache_threshold, resolve_manager)
        }
        DeclarativeStep::Cache(def) => {
            let on_miss =
                compile_declarative_steps(def.on_miss, stream_cache_threshold, resolve_manager)?;
            Ok(BuilderStep::Cache {
                repository: def.repository,
                key: def.key,
                ttl: def.ttl,
                max_entry_bytes: def.max_entry_bytes,
                coalesce_misses: def.coalesce_misses,
                on_miss,
            })
        }
        DeclarativeStep::CacheInvalidate(CacheInvalidateStepDef {
            repository,
            key,
            key_prefix,
        }) => {
            match (&key, &key_prefix) {
                (Some(_), None) | (None, Some(_)) => {}
                _ => {
                    return Err(CamelError::Config(
                        "cache_invalidate: exactly one of 'key' or 'key_prefix' is required".into(),
                    ));
                }
            }
            if let Some(key) = key.as_ref()
                && key.source.trim().is_empty()
            {
                return Err(CamelError::Config(
                    "cache_invalidate: key/key_prefix must not be empty".into(),
                ));
            }
            if let Some(key_prefix) = key_prefix.as_ref()
                && key_prefix.source.trim().is_empty()
            {
                return Err(CamelError::Config(
                    "cache_invalidate: key/key_prefix must not be empty".into(),
                ));
            }
            Ok(BuilderStep::CacheInvalidate {
                repository,
                key,
                key_prefix,
            })
        }
        DeclarativeStep::CachePeekStale(def) => Ok(BuilderStep::CachePeekStale {
            repository: def.repository,
            key: def.key,
            on_miss: camel_processor::PeekStaleMissPolicy::parse_on_miss(def.on_miss.as_deref())?,
        }),
        DeclarativeStep::CacheClear(def) => Ok(BuilderStep::CacheClear {
            repository: def.repository,
        }),
        DeclarativeStep::CacheStats(def) => Ok(BuilderStep::CacheStats {
            repository: def.repository,
        }),
        DeclarativeStep::ClaimCheck(ClaimCheckStepDef {
            repository,
            operation,
            key,
            filter,
        }) => Ok(BuilderStep::ClaimCheck {
            repository,
            operation,
            key,
            filter,
        }),
        DeclarativeStep::Sampling(SamplingStepDef { period }) => {
            Ok(BuilderStep::Sampling { period })
        }
        DeclarativeStep::Sort(SortStepDef {
            expression,
            reverse,
        }) => Ok(BuilderStep::Sort {
            expression,
            reverse,
        }),
        DeclarativeStep::Metric(spec) => Ok(BuilderStep::Metric {
            instrument: camel_api::user_metrics::MetricInstrument::from_spec(spec)?,
        }),
        DeclarativeStep::Loop(def) => {
            compile_loop_step(def, stream_cache_threshold, resolve_manager)
        }
        DeclarativeStep::Enrich(def) => Ok(BuilderStep::Enrich {
            uri: def.uri,
            strategy: def.strategy,
            timeout_ms: def.timeout_ms,
        }),
        DeclarativeStep::PollEnrich(def) => Ok(BuilderStep::PollEnrich {
            uri: def.uri,
            strategy: def.strategy,
            timeout_ms: def.timeout_ms,
        }),
        DeclarativeStep::DoTry {
            steps,
            catch,
            finally,
        } => {
            let try_steps =
                compile_declarative_steps(steps, stream_cache_threshold, resolve_manager)?;
            let catch_clauses = catch
                .into_iter()
                .map(|c| {
                    let clause_steps = compile_declarative_steps(
                        c.steps,
                        stream_cache_threshold,
                        resolve_manager,
                    )?;
                    Ok(DoTryCatchClauseBuilder {
                        exception: c.exception,
                        when: c.when,
                        code: c.code,
                        business_kind: c.business_kind,
                        on_when: c.on_when,
                        disposition: c.disposition,
                        steps: clause_steps,
                    })
                })
                .collect::<Result<Vec<_>, CamelError>>()?;
            let finally = match finally {
                Some(f) => {
                    let fsteps = compile_declarative_steps(
                        f.steps,
                        stream_cache_threshold,
                        resolve_manager,
                    )?;
                    Some(DoTryFinallyBuilder {
                        on_when: f.on_when,
                        steps: fsteps,
                    })
                }
                None => None,
            };
            Ok(BuilderStep::DeclarativeDoTry {
                try_steps,
                catch: catch_clauses,
                finally,
            })
        }
        DeclarativeStep::Resequence(def) => {
            use camel_api::resequencer::ResequenceMode;
            let mode = match def.mode {
                crate::model::ResequenceModeDef::Batch {
                    correlation,
                    sort,
                    completion,
                } => ResequenceMode::Batch {
                    correlation,
                    sort,
                    completion,
                },
                crate::model::ResequenceModeDef::Stream {
                    sequence,
                    capacity,
                    gap_timeout,
                    on_gap,
                    on_capacity_exceeded,
                    dedup,
                } => ResequenceMode::Stream {
                    sequence,
                    capacity,
                    gap_timeout,
                    on_gap,
                    on_capacity_exceeded,
                    dedup,
                },
            };
            Ok(BuilderStep::Resequence {
                policy_config: camel_api::ResequencePolicyConfig { mode },
            })
        }
    }
}

fn stream_cache_config(
    step_threshold: Option<usize>,
    stream_cache_threshold: usize,
) -> camel_api::stream_cache::StreamCacheConfig {
    camel_api::stream_cache::StreamCacheConfig::new(
        step_threshold.unwrap_or(stream_cache_threshold),
    )
}

fn compile_loop_step(
    def: LoopStepDef,
    stream_cache_threshold: usize,
    resolve_manager: ResolveManager<'_>,
) -> Result<BuilderStep, CamelError> {
    let sub_steps = compile_declarative_steps(def.steps, stream_cache_threshold, resolve_manager)?;
    Ok(BuilderStep::DeclarativeLoop {
        count: def.count,
        while_predicate: def.while_predicate,
        steps: sub_steps,
        max_iterations: def.max_iterations,
    })
}

/// Resolve the effective `remove_on_failure` flag and whether the explicit
/// at-most-once opt-in must be warned about at load time.
///
/// Under `eager`, the default rolls the reservation back so a failed child can
/// be retried; an explicit `false` keeps an at-most-once contract and warns.
/// Outside `eager` the flag is inert and defaults to `false`.
fn resolve_remove_on_failure(eager: bool, explicit: Option<bool>) -> (bool, bool) {
    match (eager, explicit) {
        (true, None) => (true, false),
        (true, Some(value)) => (value, !value),
        (false, _) => (explicit.unwrap_or(false), false),
    }
}

fn compile_idempotent_consumer_step(
    def: IdempotentConsumerStepDef,
    stream_cache_threshold: usize,
    resolve_manager: ResolveManager<'_>,
) -> Result<BuilderStep, CamelError> {
    let on_missing_key = camel_processor::OnMissingKey::parse(def.on_missing_key.as_deref())?;
    if let Some(ns) = def.namespace.as_deref() {
        camel_processor::validate_idempotent_namespace(ns)?;
    }
    let sub_steps = compile_declarative_steps(def.steps, stream_cache_threshold, resolve_manager)?;
    let eager = def.eager.unwrap_or(false);
    let (remove_on_failure, warn_at_most_once) =
        resolve_remove_on_failure(eager, def.remove_on_failure);
    if warn_at_most_once {
        tracing::warn!(
            "idempotent_consumer: eager=true with explicit remove_on_failure=false keeps an at-most-once contract — a failed child leaves the key reserved and retries skip it as duplicates"
        );
    }
    Ok(BuilderStep::IdempotentConsumer {
        repository: def.repository,
        expression: def.expression,
        steps: sub_steps,
        eager,
        remove_on_failure,
        on_missing_key,
        namespace: def.namespace,
        reservation_ttl: def.reservation_ttl,
    })
}

fn resolve_marshal_data_format(
    format: &str,
    config: &Option<serde_json::Value>,
) -> Result<std::sync::Arc<dyn camel_api::DataFormat>, CamelError> {
    if format.strip_prefix("protobuf:").is_some() {
        reject_protobuf_config(config)?;
        #[cfg(feature = "protobuf")]
        {
            let rest = format.strip_prefix("protobuf:").expect("checked prefix"); // allow-unwrap
            resolve_protobuf_dataformat(rest)
        }
        #[cfg(not(feature = "protobuf"))]
        {
            Err(CamelError::RouteError(
                "protobuf data format requires the 'protobuf' feature flag".to_string(),
            ))
        }
    } else {
        builtin_data_format_with_config(
            format,
            config.as_ref().unwrap_or(&serde_json::Value::Null),
        )?
        .ok_or_else(|| {
            CamelError::Config(format!(
                "unknown data format: '{format}'. Expected: json, xml, zip, protobuf:<path>#<Message>"
            ))
        })
    }
}

#[cfg(feature = "protobuf")]
static PROTO_CACHE: std::sync::OnceLock<camel_proto_compiler::ProtoCache> =
    std::sync::OnceLock::new();

#[cfg(feature = "protobuf")]
fn resolve_protobuf_dataformat(
    spec: &str,
) -> Result<std::sync::Arc<dyn camel_api::DataFormat>, CamelError> {
    let (proto_path, message_name) = spec.split_once('#').ok_or_else(|| {
        CamelError::RouteError(format!(
            "invalid protobuf format: 'protobuf:{}'. Expected: protobuf:<proto_path>#<MessageName>",
            spec
        ))
    })?;
    if proto_path.starts_with('/') || proto_path.contains("..") {
        return Err(CamelError::RouteError(format!(
            "proto path '{}' must be relative and cannot contain '..'",
            proto_path
        )));
    }
    let cache = PROTO_CACHE.get_or_init(camel_proto_compiler::ProtoCache::new);
    let df = camel_dataformat_protobuf::ProtobufDataFormat::new_with_cache(
        proto_path,
        message_name,
        cache,
    )?;
    Ok(std::sync::Arc::new(df))
}

fn compile_declarative_step_to_canonical(
    step: DeclarativeStep,
) -> Result<CanonicalStepSpec, CamelError> {
    match step {
        DeclarativeStep::To(ToStepDef { uri }) => Ok(CanonicalStepSpec::To { uri }),
        DeclarativeStep::Stop => Ok(CanonicalStepSpec::Stop),
        DeclarativeStep::Log(LogStepDef { message, .. }) => Ok(CanonicalStepSpec::Log {
            message: compile_log_message(message)?,
        }),
        DeclarativeStep::WireTap(WireTapStepDef { uri }) => Ok(CanonicalStepSpec::WireTap { uri }),
        DeclarativeStep::Script(ScriptStepDef { expression }) => {
            Ok(CanonicalStepSpec::Script { expression })
        }
        DeclarativeStep::Filter(def) => Ok(CanonicalStepSpec::Filter {
            predicate: def.predicate,
            steps: compile_declarative_steps_to_canonical(def.steps)?,
        }),
        DeclarativeStep::Choice(ChoiceStepDef { whens, otherwise }) => {
            let mut canonical_whens = Vec::with_capacity(whens.len());
            for when in whens {
                canonical_whens.push(CanonicalWhenSpec {
                    predicate: when.predicate,
                    steps: compile_declarative_steps_to_canonical(when.steps)?,
                });
            }
            let otherwise = match otherwise {
                Some(steps) => Some(compile_declarative_steps_to_canonical(steps)?),
                None => None,
            };
            Ok(CanonicalStepSpec::Choice {
                whens: canonical_whens,
                otherwise,
            })
        }
        DeclarativeStep::Split(def) => compile_split_step_to_canonical(def),
        DeclarativeStep::Transacted(def) => Ok(CanonicalStepSpec::Transacted(
            camel_api::runtime::CanonicalTransactedSpec {
                datasource: def.datasource,
                steps: compile_declarative_steps_to_canonical(def.steps)?,
            },
        )),
        DeclarativeStep::Aggregate(def) => compile_aggregate_step_to_canonical(def),
        DeclarativeStep::Delay(DelayStepDef {
            delay_ms,
            dynamic_header,
        }) => Ok(CanonicalStepSpec::Delay {
            delay_ms,
            dynamic_header,
        }),
        DeclarativeStep::Loop(_) => {
            let detail = canonical_contract_rejection_reason("loop")
                .unwrap_or("not included in canonical v2");
            Err(CamelError::RouteError(format!(
                "canonical v2 does not support step `loop`: {detail}"
            )))
        }
        DeclarativeStep::Validate(_) => Err(CamelError::RouteError(
            "canonical v2 does not support step `validate`".into(),
        )),
        DeclarativeStep::IdempotentConsumer(_) => Err(CamelError::RouteError(
            "canonical v2 does not support step `idempotent_consumer`".into(),
        )),
        DeclarativeStep::Cache(def) => Ok(CanonicalStepSpec::Cache {
            repository: def.repository,
            key: def.key.source,
            ttl: def.ttl,
            max_entry_bytes: def.max_entry_bytes,
            coalesce_misses: def.coalesce_misses.then_some(true),
            on_miss: compile_declarative_steps_to_canonical(def.on_miss)?,
        }),
        DeclarativeStep::CacheInvalidate(def) => Ok(CanonicalStepSpec::CacheInvalidate {
            repository: def.repository,
            key: def.key.map(|k| k.source),
            key_prefix: def.key_prefix.map(|p| p.source),
        }),
        DeclarativeStep::CachePeekStale(def) => Ok(CanonicalStepSpec::CachePeekStale {
            repository: def.repository,
            key: def.key.source,
            on_miss: def.on_miss,
        }),
        DeclarativeStep::CacheClear(def) => Ok(CanonicalStepSpec::CacheClear {
            repository: def.repository,
        }),
        DeclarativeStep::CacheStats(def) => Ok(CanonicalStepSpec::CacheStats {
            repository: def.repository,
        }),
        DeclarativeStep::ClaimCheck(_) => Err(CamelError::RouteError(
            "canonical v2 does not support step `claim_check`".into(),
        )),
        DeclarativeStep::Sampling(_) => Err(CamelError::RouteError(
            "canonical v2 does not support step `sampling`".into(),
        )),
        DeclarativeStep::Sort(_) => Err(CamelError::RouteError(
            "canonical v2 does not support step `sort`".into(),
        )),
        DeclarativeStep::Resequence(_) => Err(CamelError::RouteError(
            "canonical v2 does not support step `resequence`".into(),
        )),
        DeclarativeStep::Metric(_) => Err(CamelError::RouteError(
            "canonical v2 does not support step `metric`".into(),
        )),
        other => {
            let step_name = declarative_step_name(&other);
            let detail = canonical_contract_rejection_reason(step_name)
                .unwrap_or("not included in canonical v2");
            Err(CamelError::RouteError(format!(
                "canonical v2 does not support step `{step_name}`: {detail}"
            )))
        }
    }
}

fn compile_declarative_steps_to_canonical(
    steps: Vec<DeclarativeStep>,
) -> Result<Vec<CanonicalStepSpec>, CamelError> {
    steps
        .into_iter()
        .map(compile_declarative_step_to_canonical)
        .collect()
}

fn compile_split_step_to_canonical(def: SplitStepDef) -> Result<CanonicalStepSpec, CamelError> {
    let expression = match def.expression {
        SplitExpressionDef::BodyLines => CanonicalSplitExpressionSpec::BodyLines,
        SplitExpressionDef::BodyJsonArray => CanonicalSplitExpressionSpec::BodyJsonArray,
        SplitExpressionDef::Language(expr) => CanonicalSplitExpressionSpec::Language(expr),
        SplitExpressionDef::Stream(config) => CanonicalSplitExpressionSpec::Stream(config),
    };
    let aggregation = match def.aggregation {
        SplitAggregationDef::LastWins => CanonicalSplitAggregationSpec::LastWins,
        SplitAggregationDef::CollectAll => CanonicalSplitAggregationSpec::CollectAll,
        SplitAggregationDef::Original => CanonicalSplitAggregationSpec::Original,
    };
    Ok(CanonicalStepSpec::Split {
        expression,
        aggregation,
        parallel: def.parallel,
        parallel_limit: def.parallel_limit,
        trace_item_threshold: def.trace_item_threshold,
        stop_on_exception: def.stop_on_exception,
        steps: compile_declarative_steps_to_canonical(def.steps)?,
    })
}

fn compile_aggregate_step_to_canonical(
    def: AggregateStepDef,
) -> Result<CanonicalStepSpec, CamelError> {
    let strategy = match def.strategy {
        AggregateStrategyDef::CollectAll => CanonicalAggregateStrategySpec::CollectAll,
    };

    Ok(CanonicalStepSpec::Aggregate(CanonicalAggregateSpec {
        header: def.header,
        completion_size: def.completion_size,
        completion_timeout_ms: def.completion_timeout_ms,
        correlation_key: def.correlation_key,
        force_completion_on_stop: def.force_completion_on_stop,
        discard_on_timeout: def.discard_on_timeout,
        strategy,
        max_buckets: def.max_buckets,
        max_bucket_size: def.max_bucket_size,
        bucket_ttl_ms: def.bucket_ttl_ms,
        completion_predicate: def.completion_predicate,
    }))
}

fn compile_log_message(message: ValueSourceDef) -> Result<String, CamelError> {
    match message {
        ValueSourceDef::Literal(value) => Ok(match value {
            serde_json::Value::String(text) => text,
            other => other.to_string(),
        }),
        ValueSourceDef::Expression(LanguageExpressionDef { language, source }) => {
            if language != "simple" {
                return Err(CamelError::RouteError(format!(
                    "log.message: canonical v2 log messages only support the simple language (allowed languages: simple); got `{language}`"
                )));
            }
            Ok(source)
        }
        _ => Err(CamelError::RouteError(
            "unsupported log message source".to_string(),
        )),
    }
}

fn declarative_step_name(step: &DeclarativeStep) -> &'static str {
    match step {
        DeclarativeStep::To(_) => "to",
        DeclarativeStep::Log(_) => "log",
        DeclarativeStep::SetHeader(_) => "set_header",
        DeclarativeStep::SetHeaderIfAbsent(_) => "set_header_if_absent",
        DeclarativeStep::Throw(_) => "throw",
        DeclarativeStep::ContentNegotiation(_) => "content_negotiation",
        DeclarativeStep::RemoveHeader(_) => "remove_header",
        DeclarativeStep::SetProperty(_) => "set_property",
        DeclarativeStep::SetBody(_) => "set_body",
        DeclarativeStep::Filter(_) => "filter",
        DeclarativeStep::Choice(_) => "choice",
        DeclarativeStep::Split(_) => "split",
        DeclarativeStep::Aggregate(_) => "aggregate",
        DeclarativeStep::WireTap(_) => "wire_tap",
        DeclarativeStep::DynamicRouter(_) => "dynamic_router",
        DeclarativeStep::LoadBalance(_) => "load_balance",
        DeclarativeStep::Multicast(_) => "multicast",
        DeclarativeStep::Transacted(_) => "transacted",
        DeclarativeStep::RoutingSlip(_) => "routing_slip",
        DeclarativeStep::RecipientList(_) => "recipient_list",
        DeclarativeStep::Stop => "stop",
        DeclarativeStep::Throttle(_) => "throttle",
        DeclarativeStep::Script(_) => "script",
        DeclarativeStep::StreamCache(_) => "stream_cache",
        DeclarativeStep::ConvertBodyTo(_) => "convert_body_to",
        DeclarativeStep::Bean(_) => "bean",
        DeclarativeStep::Marshal(_) => "marshal",
        DeclarativeStep::ResponseMarshal(_) => "marshal",
        DeclarativeStep::Unmarshal(_) => "unmarshal",
        DeclarativeStep::Delay(_) => "delay",
        DeclarativeStep::Validate(_) => "validate",
        DeclarativeStep::Loop(_) => "loop",
        DeclarativeStep::Function(_) => "function",
        DeclarativeStep::Enrich(_) => "enrich",
        DeclarativeStep::PollEnrich(_) => "poll_enrich",
        DeclarativeStep::IdempotentConsumer(_) => "idempotent_consumer",
        DeclarativeStep::Cache(_) => "cache",
        DeclarativeStep::CacheInvalidate(_) => "cache_invalidate",
        DeclarativeStep::CachePeekStale(_) => "cache_peek_stale",
        DeclarativeStep::CacheClear(_) => "cache_clear",
        DeclarativeStep::CacheStats(_) => "cache_stats",
        DeclarativeStep::ClaimCheck(_) => "claim_check",
        DeclarativeStep::Sampling(_) => "sampling",
        DeclarativeStep::Sort(_) => "sort",
        DeclarativeStep::Resequence(_) => "resequence",
        DeclarativeStep::Metric(_) => "metric",
        DeclarativeStep::DoTry { .. } => "do_try",
    }
}

fn compile_split_step(
    def: SplitStepDef,
    stream_cache_threshold: usize,
    resolve_manager: ResolveManager<'_>,
) -> Result<BuilderStep, CamelError> {
    let aggregation = match def.aggregation {
        SplitAggregationDef::LastWins => SplitAggregation::LastWins,
        SplitAggregationDef::CollectAll => SplitAggregation::CollectAll,
        SplitAggregationDef::Original => SplitAggregation::Original,
    };

    match def.expression {
        SplitExpressionDef::BodyLines => {
            let config = SplitterConfig::new(split_body_lines())
                .aggregation(aggregation)
                .parallel(def.parallel)
                .stop_on_exception(def.stop_on_exception);
            let config = if let Some(limit) = def.parallel_limit {
                config.parallel_limit(limit)
            } else {
                config
            };
            let config = config.trace_item_threshold(
                def.trace_item_threshold
                    .unwrap_or(DEFAULT_TRACE_ITEM_THRESHOLD),
            );
            Ok(BuilderStep::Split {
                config,
                steps: compile_declarative_steps(
                    def.steps,
                    stream_cache_threshold,
                    resolve_manager,
                )?,
            })
        }
        SplitExpressionDef::BodyJsonArray => {
            let config = SplitterConfig::new(split_body_json_array())
                .aggregation(aggregation)
                .parallel(def.parallel)
                .stop_on_exception(def.stop_on_exception);
            let config = if let Some(limit) = def.parallel_limit {
                config.parallel_limit(limit)
            } else {
                config
            };
            let config = config.trace_item_threshold(
                def.trace_item_threshold
                    .unwrap_or(DEFAULT_TRACE_ITEM_THRESHOLD),
            );
            Ok(BuilderStep::Split {
                config,
                steps: compile_declarative_steps(
                    def.steps,
                    stream_cache_threshold,
                    resolve_manager,
                )?,
            })
        }
        SplitExpressionDef::Language(expression) => Ok(BuilderStep::DeclarativeSplit {
            expression,
            aggregation,
            parallel: def.parallel,
            parallel_limit: def.parallel_limit,
            trace_item_threshold: def.trace_item_threshold,
            stop_on_exception: def.stop_on_exception,
            steps: compile_declarative_steps(def.steps, stream_cache_threshold, resolve_manager)?,
        }),
        SplitExpressionDef::Stream(stream_config) => Ok(BuilderStep::DeclarativeStreamSplit {
            stream_config,
            aggregation,
            stop_on_exception: def.stop_on_exception,
            steps: compile_declarative_steps(def.steps, stream_cache_threshold, resolve_manager)?,
        }),
    }
}

fn compile_aggregate_step(def: AggregateStepDef) -> Result<BuilderStep, CamelError> {
    let completion_size = def.completion_size.unwrap_or(1);

    if def.completion_predicate.is_some() {
        return Err(CamelError::RouteError(
            "aggregate.completion_predicate requires the canonical route path \
             (the builder path does not lower expression predicates)"
                .to_string(),
        ));
    }

    let mut builder = AggregatorConfig::correlate_by(&def.header);

    match (def.completion_timeout_ms, completion_size) {
        (Some(timeout_ms), size) if timeout_ms > 0 && size > 1 => {
            builder = builder.complete_on_size_or_timeout(size, Duration::from_millis(timeout_ms));
        }
        (Some(timeout_ms), _) if timeout_ms > 0 => {
            builder = builder.complete_on_timeout(Duration::from_millis(timeout_ms));
        }
        (_, size) => {
            builder = builder.complete_when_size(size);
        }
    }

    builder = match def.strategy {
        AggregateStrategyDef::CollectAll => builder.strategy(AggregatorStrategy::CollectAll),
    };
    if let Some(max_buckets) = def.max_buckets {
        builder = builder.max_buckets(max_buckets);
    }
    if let Some(max_bucket_size) = def.max_bucket_size {
        builder = builder.max_bucket_size(max_bucket_size);
    }
    if let Some(ttl_ms) = def.bucket_ttl_ms {
        builder = builder.bucket_ttl(Duration::from_millis(ttl_ms));
    }
    if let Some(force) = def.force_completion_on_stop {
        builder = builder.force_completion_on_stop(force);
    }
    if let Some(discard) = def.discard_on_timeout {
        builder = builder.discard_on_timeout(discard);
    }

    let mut agg_config = builder.build()?;
    agg_config.correlation = aggregate_correlation(&def.header, def.correlation_key.as_deref());

    Ok(BuilderStep::Aggregate { config: agg_config })
}

fn compile_multicast_step(
    def: MulticastStepDef,
    stream_cache_threshold: usize,
    resolve_manager: ResolveManager<'_>,
) -> Result<BuilderStep, CamelError> {
    let aggregation = match def.aggregation {
        MulticastAggregationDef::LastWins => MulticastStrategy::LastWins,
        MulticastAggregationDef::CollectAll => MulticastStrategy::CollectAll,
        MulticastAggregationDef::Original => MulticastStrategy::Original,
    };

    let mut config = MulticastConfig::new()
        .parallel(def.parallel)
        .stop_on_exception(def.stop_on_exception)
        .aggregation(aggregation);
    if let Some(limit) = def.parallel_limit {
        config = config.parallel_limit(limit);
    }
    if let Some(timeout_ms) = def.timeout_ms {
        config = config.timeout(Duration::from_millis(timeout_ms));
    }

    Ok(BuilderStep::Multicast {
        steps: compile_declarative_steps(def.steps, stream_cache_threshold, resolve_manager)?,
        config,
    })
}

fn compile_filter_step(
    predicate: LanguageExpressionDef,
    steps: Vec<DeclarativeStep>,
    stream_cache_threshold: usize,
    resolve_manager: ResolveManager<'_>,
) -> Result<BuilderStep, CamelError> {
    Ok(BuilderStep::DeclarativeFilter {
        predicate,
        steps: compile_declarative_steps(steps, stream_cache_threshold, resolve_manager)?,
    })
}

fn compile_set_header_step(key: String, value: ValueSourceDef) -> Result<BuilderStep, CamelError> {
    Ok(BuilderStep::DeclarativeSetHeader { key, value })
}

fn compile_throw_step(
    code: String,
    kind: Option<String>,
    message: Option<ValueSourceDef>,
    data: Option<serde_json::Value>,
) -> Result<BuilderStep, CamelError> {
    Ok(BuilderStep::DeclarativeThrow {
        code,
        kind,
        message,
        data,
    })
}

fn compile_set_header_if_absent_step(
    key: String,
    value: ValueSourceDef,
) -> Result<BuilderStep, CamelError> {
    Ok(BuilderStep::DeclarativeSetHeaderIfAbsent { key, value })
}

fn compile_set_property_step(
    key: String,
    value: ValueSourceDef,
) -> Result<BuilderStep, CamelError> {
    Ok(BuilderStep::DeclarativeSetProperty {
        key,
        value_source: value,
    })
}

fn compile_set_body_step(value: ValueSourceDef) -> Result<BuilderStep, CamelError> {
    Ok(BuilderStep::DeclarativeSetBody { value })
}

fn compile_log_level(level: LogLevelDef) -> LogLevel {
    match level {
        LogLevelDef::Trace => LogLevel::Trace,
        LogLevelDef::Debug => LogLevel::Debug,
        LogLevelDef::Info => LogLevel::Info,
        LogLevelDef::Warn => LogLevel::Warn,
        LogLevelDef::Error => LogLevel::Error,
    }
}

fn validate_route(route: &DeclarativeRoute) -> Result<(), CamelError> {
    if route.from.trim().is_empty() {
        return Err(CamelError::Config(
            "route 'from' URI must not be empty".to_string(),
        ));
    }
    for step in &route.steps {
        validate_step(step)?;
    }
    if let Some(ref cb) = route.circuit_breaker {
        if cb.failure_threshold == 0 {
            return Err(CamelError::Config(
                "circuit_breaker failure_threshold must be > 0".to_string(),
            ));
        }
        if cb.open_duration_ms == 0 {
            return Err(CamelError::Config(
                "circuit_breaker open_duration_ms must be > 0".to_string(),
            ));
        }
        for s in &cb.fallback {
            validate_step(s)?;
        }
    }
    if let Some(ref eh) = route.error_handler {
        validate_error_handler(eh)?;
    }
    if let Some(ref attrs) = route.trace_attributes {
        camel_api::validate_trace_attributes(&route.route_id, attrs)
            .map_err(CamelError::TraceAttribute)?;
    }
    Ok(())
}

/// Load-time guard for a static destination URI: a `${…}` token from a
/// runtime namespace (or a `{{…}}` placeholder) in the URI location would be
/// sent literally instead of per exchange, so loading rejects it and names the
/// dynamic-destination alternatives. See [`camel_core::destination_template`].
fn guard_static_destination(step: &str, uri: &str) -> Result<(), CamelError> {
    match camel_core::destination_template::runtime_template_token(uri) {
        Some(token) => {
            Err(camel_core::destination_template::destination_rejection_error(step, uri, &token))
        }
        None => Ok(()),
    }
}

fn validate_step(step: &DeclarativeStep) -> Result<(), CamelError> {
    match step {
        DeclarativeStep::To(ToStepDef { uri }) => {
            if uri.trim().is_empty() {
                return Err(CamelError::Config(
                    "step 'to' URI must not be empty".to_string(),
                ));
            }
            guard_static_destination("to", uri)?;
        }
        DeclarativeStep::WireTap(WireTapStepDef { uri }) => {
            if uri.trim().is_empty() {
                return Err(CamelError::Config(
                    "step 'wire_tap' URI must not be empty".to_string(),
                ));
            }
            guard_static_destination("wire_tap", uri)?;
        }
        DeclarativeStep::Enrich(EnrichStepDef { uri, .. }) => {
            guard_static_destination("enrich", uri)?;
        }
        DeclarativeStep::PollEnrich(EnrichStepDef { uri, .. }) => {
            guard_static_destination("poll_enrich", uri)?;
        }
        DeclarativeStep::Cache(def) => {
            for s in &def.on_miss {
                validate_step(s)?;
            }
        }
        DeclarativeStep::SetHeader(SetHeaderStepDef { key, .. }) => {
            if key.trim().is_empty() {
                return Err(CamelError::Config(
                    "set_header key must not be empty".to_string(),
                ));
            }
        }
        DeclarativeStep::SetHeaderIfAbsent(SetHeaderStepDef { key, .. }) => {
            if key.trim().is_empty() {
                return Err(CamelError::Config(
                    "set_header_if_absent key must not be empty".to_string(),
                ));
            }
        }
        DeclarativeStep::Throw(ThrowStepDef {
            code, kind, data, ..
        }) => {
            if code.trim().is_empty() {
                return Err(CamelError::Config(
                    "throw code must not be empty".to_string(),
                ));
            }
            if kind.as_deref().is_some_and(|k| k.trim().is_empty()) {
                return Err(CamelError::Config(
                    "throw kind must not be empty".to_string(),
                ));
            }
            if data.as_ref().is_some_and(|d| !d.is_object()) {
                return Err(CamelError::Config(
                    "throw data must be a JSON object".to_string(),
                ));
            }
        }
        DeclarativeStep::RemoveHeader(RemoveHeaderStepDef { key, .. }) => {
            if key.trim().is_empty() {
                return Err(CamelError::Config(
                    "remove_header key must not be empty".to_string(),
                ));
            }
        }
        DeclarativeStep::SetProperty(SetPropertyStepDef { key, .. }) => {
            if key.trim().is_empty() {
                return Err(CamelError::Config(
                    "set_property key must not be empty".to_string(),
                ));
            }
        }
        DeclarativeStep::Throttle(ThrottleStepDef {
            max_requests,
            period_ms,
            steps,
            ..
        }) => {
            if *max_requests == 0 {
                return Err(CamelError::Config(
                    "throttle max_requests must be > 0".to_string(),
                ));
            }
            if *period_ms == 0 {
                return Err(CamelError::Config(
                    "throttle period_ms must be > 0".to_string(),
                ));
            }
            for s in steps {
                validate_step(s)?;
            }
        }
        DeclarativeStep::Delay(DelayStepDef { delay_ms, .. }) => {
            if *delay_ms == 0 {
                return Err(CamelError::Config("delay delay_ms must be > 0".to_string()));
            }
        }
        DeclarativeStep::Filter(def) => {
            for s in &def.steps {
                validate_step(s)?;
            }
        }
        DeclarativeStep::Choice(ChoiceStepDef { whens, otherwise }) => {
            for when in whens {
                for s in &when.steps {
                    validate_step(s)?;
                }
            }
            if let Some(steps) = otherwise {
                for s in steps {
                    validate_step(s)?;
                }
            }
        }
        DeclarativeStep::Split(def) => {
            for s in &def.steps {
                validate_step(s)?;
            }
        }
        DeclarativeStep::Multicast(def) => {
            if def.timeout_ms.is_some_and(|t| t == 0) {
                return Err(CamelError::Config(
                    "multicast timeout_ms must be > 0".to_string(),
                ));
            }
            for s in &def.steps {
                validate_step(s)?;
            }
        }
        DeclarativeStep::Transacted(def) => {
            if def.datasource.trim().is_empty() {
                return Err(CamelError::Config(
                    "transacted datasource must not be empty".to_string(),
                ));
            }
            for s in &def.steps {
                validate_step(s)?;
            }
        }
        DeclarativeStep::LoadBalance(def) => {
            for s in &def.steps {
                validate_step(s)?;
            }
        }
        DeclarativeStep::Loop(def) => {
            if def.max_iterations.is_some_and(|m| m == 0) {
                return Err(CamelError::Config("max_iterations must be > 0".to_string()));
            }
            if def.count.is_some_and(|c| c == 0) {
                return Err(CamelError::Config("loop count must be > 0".to_string()));
            }
            let effective = def.max_iterations.unwrap_or(MAX_LOOP_ITERATIONS);
            if def.count.is_some_and(|c| c > effective) {
                return Err(CamelError::Config(format!(
                    "loop count must be <= max_iterations ({effective})"
                )));
            }
            if def.count.is_some_and(|c| c > 0) && def.while_predicate.is_some() {
                return Err(CamelError::Config(
                    "loop cannot have both count and predicate".to_string(),
                ));
            }
            for s in &def.steps {
                validate_step(s)?;
            }
        }
        DeclarativeStep::Aggregate(def) => {
            if def
                .correlation_key
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty())
            {
                // Expression source present.
            } else if def.correlation_key.is_some() {
                return Err(CamelError::Config(
                    "aggregate.correlation_key cannot be empty".to_string(),
                ));
            } else if !def.header.trim().is_empty() {
                // Header source present.
            } else {
                return Err(CamelError::Config(
                    "aggregate requires a correlation source: header or correlation_key"
                        .to_string(),
                ));
            }
        }
        DeclarativeStep::IdempotentConsumer(def) => {
            if def.repository.trim().is_empty() {
                return Err(CamelError::Config(
                    "idempotent_consumer repository must not be empty".to_string(),
                ));
            }
            if def.expression.source.trim().is_empty() {
                return Err(CamelError::Config(
                    "idempotent_consumer expression must not be empty".to_string(),
                ));
            }
            for s in &def.steps {
                validate_step(s)?;
            }
        }
        // Steps without validation-relevant fields
        DeclarativeStep::Log(_)
        | DeclarativeStep::SetBody(_)
        | DeclarativeStep::Script(_)
        | DeclarativeStep::StreamCache(_)
        | DeclarativeStep::Stop
        | DeclarativeStep::ConvertBodyTo(_)
        | DeclarativeStep::Bean(_)
        | DeclarativeStep::Marshal(_)
        | DeclarativeStep::ResponseMarshal(_)
        | DeclarativeStep::Unmarshal(_)
        | DeclarativeStep::Validate(_)
        | DeclarativeStep::Function(_)
        | DeclarativeStep::DynamicRouter(_)
        | DeclarativeStep::RoutingSlip(_)
        | DeclarativeStep::RecipientList(_)
        | DeclarativeStep::ClaimCheck(_)
        | DeclarativeStep::CacheInvalidate(_)
        | DeclarativeStep::CachePeekStale(_)
        | DeclarativeStep::CacheClear(_)
        | DeclarativeStep::CacheStats(_)
        | DeclarativeStep::Sampling(_)
        | DeclarativeStep::Sort(_)
        | DeclarativeStep::Resequence(_)
        | DeclarativeStep::Metric(_)
        | DeclarativeStep::ContentNegotiation(_) => {}
        DeclarativeStep::DoTry {
            steps,
            catch,
            finally,
        } => {
            for s in steps {
                validate_step(s)?;
            }
            for c in catch {
                for s in &c.steps {
                    validate_step(s)?;
                }
            }
            if let Some(f) = finally {
                for s in &f.steps {
                    validate_step(s)?;
                }
            }
        }
    }
    Ok(())
}

fn validate_error_handler(eh: &DeclarativeErrorHandler) -> Result<(), CamelError> {
    if let Some(ref retry) = eh.retry {
        validate_redelivery_policy(retry)?;
    }
    if let Some(ref uri) = eh.dead_letter_channel {
        guard_static_destination("dead_letter_channel", uri)?;
    }
    if let Some(ref exceptions) = eh.on_exceptions {
        for clause in exceptions {
            if !clause.steps.is_empty() && clause.handled_by.is_some() {
                return Err(CamelError::ConfigValidation(
                    ConfigValidationError::OnExceptionStepsHandledByConflict,
                ));
            }
            if let Some(ref uri) = clause.handled_by {
                guard_static_destination("handled_by", uri)?;
            }
            if let Some(ref retry) = clause.retry {
                validate_redelivery_policy(retry)?;
            }
        }
    }
    Ok(())
}

fn validate_redelivery_policy(policy: &DeclarativeRedeliveryPolicy) -> Result<(), CamelError> {
    if policy.max_attempts == 0 {
        return Err(CamelError::Config(
            "redelivery max_attempts must be > 0".to_string(),
        ));
    }
    if policy.initial_delay_ms == 0 {
        return Err(CamelError::Config(
            "redelivery initial_delay_ms must be > 0".to_string(),
        ));
    }
    if policy.max_delay_ms == 0 {
        return Err(CamelError::Config(
            "redelivery max_delay_ms must be > 0".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        AggregateStrategyDef, BeanStepDef, BodyTypeDef, CacheClearStepDef, CacheInvalidateStepDef,
        CachePeekStaleStepDef, CacheStatsStepDef, CacheStepDef, ChoiceStepDef,
        ContentNegotiationStepDef, DataFormatDef, DeclarativeCircuitBreaker,
        DeclarativeConcurrency, DeclarativeErrorHandler, DeclarativeOnException,
        DeclarativeRedeliveryPolicy, DeclarativeRoute, DeclarativeSecurityPolicy, DelayStepDef,
        DynamicRouterStepDef, FilterStepDef, LanguageExpressionDef, LoadBalanceStepDef,
        LoadBalanceStrategyDef, LogLevelDef, LogStepDef, LoopStepDef, MulticastAggregationDef,
        MulticastStepDef, RecipientListStepDef, RoutingSlipStepDef, SetBodyStepDef,
        SetHeaderStepDef, SetPropertyStepDef, SplitAggregationDef, SplitExpressionDef,
        SplitStepDef, StreamCacheStepDef, ThrottleStepDef, ThrottleStrategyDef, ToStepDef,
        TransactedStepDef, ValueSourceDef, WhenStepDef, WireTapStepDef,
    };
    use crate::test_support::test_authenticator;
    use async_trait::async_trait;
    use serde_json::Value;

    fn make_predicate(simple_src: &str) -> LanguageExpressionDef {
        LanguageExpressionDef {
            language: "simple".into(),
            source: simple_src.into(),
        }
    }

    #[test]
    fn compile_content_negotiation_step_emits_processor() {
        let step = DeclarativeStep::ContentNegotiation(ContentNegotiationStepDef {
            consumes: "application/json".into(),
            produces: "application/json".into(),
            check_content_type: true,
        });
        let result = compile_declarative_step(step);
        assert!(matches!(result, Ok(BuilderStep::Classified(_))));
    }

    #[tokio::test]
    async fn compile_negotiation_check_respects_bodyless_flag() {
        fn def(check_content_type: bool) -> DeclarativeStep {
            DeclarativeStep::ContentNegotiation(ContentNegotiationStepDef {
                consumes: "application/json".into(),
                produces: "application/json".into(),
                check_content_type,
            })
        }

        let BuilderStep::Classified(strict_op) = compile_declarative_step(def(true)).unwrap()
        else {
            panic!("check_content_type=true must emit a processor");
        };
        let strict = strict_op.into_inner();
        let BuilderStep::Classified(loose_op) = compile_declarative_step(def(false)).unwrap()
        else {
            panic!("check_content_type=false must emit a processor");
        };
        let loose = loose_op.into_inner();

        let mut msg = camel_api::Message::default();
        msg.set_header("Content-Type", "text/plain");
        msg.set_header("Accept", "application/json");
        let exchange = camel_api::Exchange::new(msg);

        use tower::ServiceExt;

        let strict_result = strict.oneshot(exchange.clone()).await;
        assert!(
            matches!(strict_result, Err(CamelError::UnsupportedMediaType { .. })),
            "check_content_type=true must reject Content-Type text/plain with 415"
        );

        let loose_result = loose.oneshot(exchange).await;
        assert!(
            loose_result.is_ok(),
            "check_content_type=false must pass the exchange through"
        );
    }

    #[test]
    fn test_compile_error_handler_on_exceptions_order_preserved() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: Some("log:dlc".into()),
            retry: None,
            on_exceptions: Some(vec![
                DeclarativeOnException {
                    kind: Some("Io".into()),
                    message_contains: None,
                    status_range: None,
                    code: None,
                    retry: Some(DeclarativeRedeliveryPolicy {
                        max_attempts: 3,
                        initial_delay_ms: 10,
                        multiplier: 2.0,
                        max_delay_ms: 100,
                        jitter_factor: 0.0,
                    }),
                    steps: vec![],
                    handled: None,
                    continued: None,
                    handled_by: Some("log:io".into()),
                },
                DeclarativeOnException {
                    kind: Some("ProcessorError".into()),
                    message_contains: Some("validation".into()),
                    status_range: None,
                    code: None,
                    retry: Some(DeclarativeRedeliveryPolicy {
                        max_attempts: 1,
                        initial_delay_ms: 5,
                        multiplier: 2.0,
                        max_delay_ms: 50,
                        jitter_factor: 0.0,
                    }),
                    steps: vec![],
                    handled: None,
                    continued: None,
                    handled_by: None,
                },
            ]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 2);
        assert_eq!(
            config.policies[0].retry.as_ref().map(|p| p.max_attempts),
            Some(3)
        );
        assert_eq!(
            config.policies[1].retry.as_ref().map(|p| p.max_attempts),
            Some(1)
        );
    }

    #[test]
    fn clause_retry_override_is_total_and_route_retry_is_default() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: Some(DeclarativeRedeliveryPolicy {
                max_attempts: 4,
                initial_delay_ms: 100,
                multiplier: 2.0,
                max_delay_ms: 1000,
                jitter_factor: 0.0,
            }),
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("Io".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: Some(DeclarativeRedeliveryPolicy {
                    max_attempts: 2,
                    initial_delay_ms: 5,
                    multiplier: 3.0,
                    max_delay_ms: 50,
                    jitter_factor: 0.0,
                }),
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 2);
        // The clause override is total: every clause field wins over the
        // route default, with no field-wise merge.
        let clause_retry = config.policies[0]
            .retry
            .as_ref()
            .expect("the clause policy must carry retry");
        assert_eq!(clause_retry.max_attempts, 2);
        assert_eq!(clause_retry.initial_delay, Duration::from_millis(5));
        assert_eq!(clause_retry.multiplier, 3.0);
        assert_eq!(clause_retry.max_delay, Duration::from_millis(50));
        // The catch-all carrying the route default is appended last.
        let route_retry = config.policies[1]
            .retry
            .as_ref()
            .expect("the catch-all must carry the route retry");
        assert_eq!(route_retry.max_attempts, 4);
        assert_eq!(route_retry.initial_delay, Duration::from_millis(100));
        assert_eq!(route_retry.multiplier, 2.0);
        assert_eq!(route_retry.max_delay, Duration::from_millis(1000));
    }

    #[test]
    fn clause_without_retry_inherits_route_policy() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: Some(DeclarativeRedeliveryPolicy {
                max_attempts: 4,
                initial_delay_ms: 100,
                multiplier: 2.0,
                max_delay_ms: 1000,
                jitter_factor: 0.0,
            }),
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("Io".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(
            config.policies[0].retry.as_ref().map(|p| p.max_attempts),
            Some(4),
            "an omitting clause must inherit the route-level retry"
        );
        let inherited = config.policies[0]
            .retry
            .as_ref()
            .expect("the clause policy must carry the inherited retry");
        assert_eq!(inherited.initial_delay, Duration::from_millis(100));
        assert_eq!(inherited.multiplier, 2.0);
        assert_eq!(inherited.max_delay, Duration::from_millis(1000));
        // The catch-all still carries the route default too.
        assert_eq!(config.policies.len(), 2);
        assert_eq!(
            config.policies[1].retry.as_ref().map(|p| p.max_attempts),
            Some(4)
        );
    }

    #[test]
    fn no_retry_blocks_produce_no_redelivery_policy() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("Io".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert!(
            !config.policies.is_empty(),
            "the clause still compiles a policy"
        );
        assert!(
            config.policies.iter().all(|policy| policy.retry.is_none()),
            "no retry block anywhere must leave every policy redelivery-free"
        );
    }

    #[test]
    fn test_compile_error_handler_use_original_message_dlc_only() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: Some("log:dlc".into()),
            retry: None,
            on_exceptions: None,
            use_original_message: true,
        })
        .expect("compile should succeed");

        assert!(
            config.use_original_message,
            "use_original_message must reach the compiled ErrorHandlerConfig \
             for a DLC-only error handler"
        );
    }

    #[test]
    fn test_compile_error_handler_use_original_message_retry_only() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: Some(DeclarativeRedeliveryPolicy {
                max_attempts: 2,
                initial_delay_ms: 10,
                multiplier: 2.0,
                max_delay_ms: 100,
                jitter_factor: 0.0,
            }),
            on_exceptions: None,
            use_original_message: true,
        })
        .expect("compile should succeed");

        assert!(
            config.use_original_message,
            "use_original_message must reach the compiled ErrorHandlerConfig \
             for a retry-only error handler"
        );
        assert!(
            !config.policies.is_empty(),
            "retry-only error handler must compile a policy"
        );
    }

    #[test]
    fn test_compile_error_handler_use_original_message_on_exceptions() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("Io".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: Some(true),
                continued: None,
                handled_by: Some("log:io".into()),
            }]),
            use_original_message: true,
        })
        .expect("compile should succeed");

        assert!(
            config.use_original_message,
            "use_original_message must reach the compiled ErrorHandlerConfig \
             for an on_exceptions error handler"
        );
        assert!(
            !config.policies.is_empty(),
            "on_exceptions error handler must compile a policy"
        );
    }

    #[test]
    fn test_compile_error_handler_use_original_message_default_false() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: Some("log:dlc".into()),
            retry: None,
            on_exceptions: None,
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert!(
            !config.use_original_message,
            "use_original_message must stay false when the declarative handler \
             does not opt in"
        );
    }

    #[test]
    fn test_compile_error_handler_unknown_kind_returns_config_error() {
        let err = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("NotRealKind".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .err()
        .expect("should fail");

        assert!(matches!(err, CamelError::Config(_)));
    }

    #[test]
    fn test_compile_error_handler_invalid_clause_without_matcher() {
        let err = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: None,
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .err()
        .expect("should fail");

        assert!(matches!(err, CamelError::Config(_)));
    }

    #[test]
    fn test_compile_error_handler_legacy_retry_still_supported() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: Some("log:dlc".into()),
            retry: Some(DeclarativeRedeliveryPolicy {
                max_attempts: 2,
                initial_delay_ms: 100,
                multiplier: 2.0,
                max_delay_ms: 1000,
                jitter_factor: 0.0,
            }),
            on_exceptions: None,
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 1);
        assert_eq!(
            config.policies[0].retry.as_ref().map(|p| p.max_attempts),
            Some(2)
        );
    }

    #[test]
    fn test_compile_error_handler_kind_list_guard() {
        let expected = vec![
            "ComponentNotFound",
            "EndpointCreationFailed",
            "ProcessorError",
            "TypeConversionFailed",
            "InvalidUri",
            "ChannelClosed",
            "RouteError",
            "Io",
            "DeadLetterChannelFailed",
            "CircuitOpen",
            "HttpOperationFailed",
            "ConsumerStopping",
            "Config",
            "AlreadyConsumed",
            "StreamLimitExceeded",
            "Unauthenticated",
            "Unauthorized",
            "AuthProviderUnavailable",
            "UnsupportedMediaType",
            "NotAcceptable",
            "ProcessorErrorWithSource",
            "ValidationError",
            "ExpressionFailed",
            "Business",
            "Transaction",
        ];

        assert_eq!(supported_exception_kinds(), expected);
    }

    #[test]
    fn vocabulary_accepts_business_kind() {
        let vocab = supported_exception_kinds();
        assert!(
            vocab.contains(&"Business"),
            "Business must be an accepted on_exceptions kind, got: {vocab:?}"
        );
    }

    /// Every `CamelError` variant id. Source of truth: the enum arms in
    /// crates/camel-api/src/error.rs.
    ///
    /// Adding a CamelError variant requires extending this table and the
    /// exhaustive `variant_name_covers_all_variants` test in
    /// crates/camel-api/src/error.rs (bd rc-5u8co) — reviewed manual step.
    const ALL_CAMEL_ERROR_VARIANTS: &[&str] = &[
        "AlreadyConsumed",
        "AuthProviderUnavailable",
        "ChannelClosed",
        "CircuitOpen",
        "ComponentNotFound",
        "Config",
        "ConfigInstrument",
        "ConfigValidation",
        "ConsumerStopping",
        "DeadLetterChannelFailed",
        "EndpointCreationFailed",
        "EndpointCreationFailedWithSource",
        "EndpointUri",
        "ExpressionFailed",
        "HostCapability",
        "HttpOperationFailed",
        "InvalidUri",
        "Io",
        "NotAcceptable",
        "ProcessorError",
        "ProcessorErrorWithSource",
        "RouteError",
        "StreamLimitExceeded",
        "TemplateReload",
        "TraceAttribute",
        "TypeConversionFailed",
        "Unauthenticated",
        "Unauthorized",
        "UnsupportedMediaType",
        "UserMetric",
        "ValidationError",
        "Business",
        "Transaction",
        "WithCleanup",
    ];

    /// Intentionally unmatchable variants: startup fail-fast variants AND
    /// audited control-plane-only variants (raised outside the data-plane
    /// pipeline, so an `on_exceptions` clause could never fire for them on a
    /// built-in path; rc-5u8co, rc-u5wt1). They abort route
    /// compilation/creation or never reach the route error handler.
    /// `InvalidUri` is deliberately absent from this set (runtime
    /// producer-side raise path; see the vocabulary doc comment above), so
    /// classifying it here would break the disjoint-union guard.
    const STARTUP_UNMATCHABLE_VARIANTS: &[&str] = &[
        "ConfigInstrument",
        "ConfigValidation",
        "EndpointUri",
        "HostCapability",
        "TemplateReload",
        "TraceAttribute",
        "UserMetric",
    ];

    /// Variants grouped under an existing kind value (sedamatch dsl delta):
    /// the kind value matches the whole failure family via
    /// `exception_kind_matches`, so no distinct kind value exists for the
    /// grouped variant.
    const GROUPED_UNDER_KIND: &[(&str, &str)] =
        &[("EndpointCreationFailedWithSource", "EndpointCreationFailed")];

    /// Variants that are transparent wrappers over another failure: the
    /// wrapper carries context (cleanup) but classification and structural
    /// matching delegate to the inner primary, so it has no kind value of its
    /// own and handlers never match it directly.
    const TRANSPARENT_WRAPPER_VARIANTS: &[&str] = &["WithCleanup"];

    #[test]
    fn test_exception_kind_vocabulary_classification_guard() {
        assert_eq!(
            ALL_CAMEL_ERROR_VARIANTS.len(),
            34,
            "ALL_CAMEL_ERROR_VARIANTS must enumerate every CamelError variant"
        );
        assert_eq!(
            ALL_CAMEL_ERROR_VARIANTS
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            34
        ); // dupe+omission swap would keep len==34

        let vocab = supported_exception_kinds();

        // No pseudo-kinds: every accepted kind must name a real CamelError
        // variant (bd rc-5u8co stale-note resolution).
        for kind in &vocab {
            assert!(
                ALL_CAMEL_ERROR_VARIANTS.contains(kind),
                "supported exception kind '{kind}' is not a CamelError variant"
            );
        }

        // Disjoint union: every variant is classified in exactly one of the
        // vocabulary, the intentionally-unmatchable set
        // (STARTUP_UNMATCHABLE_VARIANTS), the grouped-under-kind set, or the
        // transparent-wrapper set, and no classification set contains a
        // non-variant.
        for variant in ALL_CAMEL_ERROR_VARIANTS {
            let hits = usize::from(vocab.contains(variant))
                + usize::from(STARTUP_UNMATCHABLE_VARIANTS.contains(variant))
                + usize::from(GROUPED_UNDER_KIND.iter().any(|(name, _)| *name == *variant))
                + usize::from(TRANSPARENT_WRAPPER_VARIANTS.contains(variant));
            assert_eq!(
                hits, 1,
                "CamelError variant '{variant}' must be classified in exactly one \
                 of: the vocabulary, STARTUP_UNMATCHABLE_VARIANTS, \
                 GROUPED_UNDER_KIND, TRANSPARENT_WRAPPER_VARIANTS"
            );
        }
        // Every grouped variant and its target kind value must be real, and
        // the target must remain an ACCEPTED kind value — a future demotion
        // of the grouped target out of the vocabulary would leave the
        // grouping pointing at an unmatchable kind.
        for (variant, kind) in GROUPED_UNDER_KIND {
            assert!(
                ALL_CAMEL_ERROR_VARIANTS.contains(variant),
                "classification entry '{variant}' is not a CamelError variant"
            );
            assert!(
                ALL_CAMEL_ERROR_VARIANTS.contains(kind),
                "grouped kind value '{kind}' is not a CamelError variant"
            );
            assert!(
                vocab.contains(kind),
                "grouped kind value '{kind}' is not an accepted on_exceptions kind"
            );
        }
        for entry in STARTUP_UNMATCHABLE_VARIANTS
            .iter()
            .chain(TRANSPARENT_WRAPPER_VARIANTS)
        {
            assert!(
                ALL_CAMEL_ERROR_VARIANTS.contains(entry),
                "classification entry '{entry}' is not a CamelError variant"
            );
        }
    }

    #[test]
    fn classification_table_pins_business_variant() {
        // `Business` must be classified in exactly one bucket — the accepted
        // kind vocabulary — and its representative error must be matchable
        // under the `Business` kind value so an `on_exceptions` clause can
        // dispatch it.
        assert!(
            ALL_CAMEL_ERROR_VARIANTS.contains(&"Business"),
            "ALL_CAMEL_ERROR_VARIANTS must enumerate the Business variant"
        );
        assert!(supported_exception_kinds().contains(&"Business"));
        assert!(!STARTUP_UNMATCHABLE_VARIANTS.contains(&"Business"));
        assert!(
            !GROUPED_UNDER_KIND
                .iter()
                .any(|(variant, _)| *variant == "Business")
        );

        let err = sample_error_for_kind("Business");
        assert!(
            exception_kind_matches("Business", &err),
            "Business kind must match its representative error"
        );
    }

    #[test]
    fn transaction_kind_is_supported_and_matches() {
        // sqltrans-exec step 3: the Transaction kind is decided — the
        // vocabulary accepts it, every `TransactionError` variant matches it,
        // and it is promoted out of the intentionally-unmatchable set. The
        // runtime raise path lands with the session runtime (S2b) without
        // reopening the decision.
        let err = CamelError::Transaction(camel_api::transaction::TransactionError::CommitFailed {
            datasource: "pg".into(),
            reason: "deferred fk".into(),
        });
        assert!(
            exception_kind_matches("Transaction", &err),
            "Transaction kind must match its representative error"
        );
        assert!(supported_exception_kinds().contains(&"Transaction"));
        assert!(!STARTUP_UNMATCHABLE_VARIANTS.contains(&"Transaction"));
        // ManagerMissing is raised at route build; the same kind must match it too.
        let load_err =
            CamelError::Transaction(camel_api::transaction::TransactionError::ManagerMissing {
                datasource: "pg".into(),
            });
        assert!(exception_kind_matches("Transaction", &load_err));
    }

    #[test]
    fn all_camel_error_variants_includes_with_cleanup() {
        assert_eq!(
            ALL_CAMEL_ERROR_VARIANTS.len(),
            34,
            "ALL_CAMEL_ERROR_VARIANTS must enumerate every CamelError variant"
        );
        assert!(
            ALL_CAMEL_ERROR_VARIANTS.contains(&"WithCleanup"),
            "ALL_CAMEL_ERROR_VARIANTS must enumerate the WithCleanup carry"
        );
        assert_eq!(TRANSPARENT_WRAPPER_VARIANTS, &["WithCleanup"]);

        // The carry is not a matchable kind: no vocabulary entry, and no
        // other classification bucket claims it.
        assert!(!supported_exception_kinds().contains(&"WithCleanup"));
        assert!(!STARTUP_UNMATCHABLE_VARIANTS.contains(&"WithCleanup"));
        assert!(
            !GROUPED_UNDER_KIND
                .iter()
                .any(|(variant, _)| *variant == "WithCleanup")
        );
    }

    #[test]
    fn on_exception_transaction_kind_matches_wrapped_timeout() {
        use camel_api::transaction::{TransactionError, TransactionOutcome};

        let cleanup = TransactionError::RollbackUncertain {
            datasource: "pg".into(),
        };
        let wrapped_timeout = CamelError::Transaction(TransactionError::Timeout {
            datasource: "pg".into(),
            elapsed_ms: 30,
        })
        .with_cleanup(cleanup, TransactionOutcome::Detached);

        assert!(
            exception_kind_matches("Transaction", &wrapped_timeout),
            "a wrapped Transaction error must match the Transaction kind"
        );
        assert!(
            !exception_kind_matches("Io", &wrapped_timeout),
            "a wrapped Transaction error must not match an unrelated kind"
        );

        let wrapped_processor = CamelError::ProcessorError("boom".into()).with_cleanup(
            TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            TransactionOutcome::Detached,
        );
        assert!(
            exception_kind_matches("ProcessorError", &wrapped_processor),
            "a wrapped ProcessorError must match the ProcessorError kind"
        );

        let wrapped_unauthenticated = CamelError::Unauthenticated("no token".into()).with_cleanup(
            TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            TransactionOutcome::Detached,
        );
        assert!(
            exception_kind_matches("Unauthenticated", &wrapped_unauthenticated),
            "a wrapped Unauthenticated must match the Unauthenticated kind"
        );
    }

    #[test]
    fn on_exception_business_code_matches_wrapped_business() {
        use camel_api::transaction::{TransactionError, TransactionOutcome};

        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: None,
                message_contains: None,
                status_range: None,
                code: Some("ORDER_NOT_FOUND".into()),
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 1);
        let cleanup = || {
            (
                TransactionError::RollbackUncertain {
                    datasource: "pg".into(),
                },
                TransactionOutcome::Detached,
            )
        };

        let (cleanup_error, outcome) = cleanup();
        let wrapped = CamelError::Business {
            code: "ORDER_NOT_FOUND".into(),
            kind: "not-found".into(),
            message: "missing".into(),
            data: None,
        }
        .with_cleanup(cleanup_error, outcome);
        assert!(
            (config.policies[0].matches)(&wrapped),
            "a wrapped Business with the clause code must match"
        );

        let (cleanup_error, outcome) = cleanup();
        let other = CamelError::Business {
            code: "ORDER_ALREADY_SHIPPED".into(),
            kind: "conflict".into(),
            message: "already shipped".into(),
            data: None,
        }
        .with_cleanup(cleanup_error, outcome);
        assert!(
            !(config.policies[0].matches)(&other),
            "a wrapped Business with a different code must not match"
        );
    }

    #[test]
    fn status_range_parses_bounds_single_and_trimmed() {
        assert_eq!(
            parse_status_range("400-499").expect("400-499 must parse"),
            (400, 499),
            "a LO-HI range parses to its inclusive bounds"
        );
        assert_eq!(
            parse_status_range("503").expect("503 must parse"),
            (503, 503),
            "a single status parses to lo == hi"
        );
        assert_eq!(
            parse_status_range(" 400 - 499 ").expect(" 400 - 499  must parse"),
            (400, 499),
            "surrounding whitespace is trimmed"
        );
    }

    #[test]
    fn status_range_rejects_invalid_forms_naming_the_field() {
        for raw in [
            "",
            "4xx",
            "+400",
            "-400",
            "400-",
            "400-499-500",
            "499-400",
            "99-100",
            "600-699",
            "99999",
        ] {
            let err = parse_status_range(raw)
                .expect_err("invalid status_range must be rejected as a parse error");
            match err {
                CamelError::RouteError(msg) => {
                    assert!(
                        msg.contains("`status_range`"),
                        "rejection for {raw:?} must name the `status_range` field, got: {msg}"
                    );
                    assert!(
                        msg.contains(raw),
                        "rejection for {raw:?} must include the rejected input, got: {msg}"
                    );
                }
                other => {
                    panic!("invalid status_range {raw:?} must yield RouteError, got: {other:?}")
                }
            }
        }
    }

    #[test]
    fn status_range_conjunct_matches_only_http_in_range() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: None,
                message_contains: None,
                status_range: Some("400-499".into()),
                code: None,
                retry: None,
                steps: vec![],
                handled: Some(true),
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 1, "one clause yields one policy");
        let matches = |err: &CamelError| (config.policies[0].matches)(err);

        let in_range = CamelError::HttpOperationFailed {
            method: "GET".into(),
            url: "http://x".into(),
            status_code: 404,
            status_text: "Not Found".into(),
            response_body: None,
        };
        assert!(
            matches(&in_range),
            "HttpOperationFailed 404 must match 400-499"
        );

        let out_of_range = CamelError::HttpOperationFailed {
            method: "GET".into(),
            url: "http://x".into(),
            status_code: 500,
            status_text: "Internal Server Error".into(),
            response_body: None,
        };
        assert!(
            !matches(&out_of_range),
            "HttpOperationFailed 500 must not match 400-499"
        );

        let business = CamelError::Business {
            code: "X".into(),
            kind: "test".into(),
            message: "m".into(),
            data: None,
        };
        assert!(
            !matches(&business),
            "Business must not match a status_range-only clause"
        );

        let processor = CamelError::ProcessorError("boom".into());
        assert!(
            !matches(&processor),
            "ProcessorError must not match a status_range-only clause"
        );
    }

    #[test]
    fn status_range_conjunct_matches_wrapped_error_through_primary() {
        use camel_api::transaction::{TransactionError, TransactionOutcome};

        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: None,
                message_contains: None,
                status_range: Some("400-499".into()),
                code: None,
                retry: None,
                steps: vec![],
                handled: Some(true),
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 1, "one clause yields one policy");

        let wrapped = CamelError::WithCleanup {
            primary: Box::new(CamelError::HttpOperationFailed {
                method: "GET".into(),
                url: "http://x".into(),
                status_code: 404,
                status_text: "Not Found".into(),
                response_body: None,
            }),
            cleanup: TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            outcome: TransactionOutcome::Committed,
        };
        assert!(
            (config.policies[0].matches)(&wrapped),
            "a wrapped HttpOperationFailed 404 primary must match 400-499"
        );

        let wrapped_out_of_range = CamelError::WithCleanup {
            primary: Box::new(CamelError::HttpOperationFailed {
                method: "GET".into(),
                url: "http://x".into(),
                status_code: 500,
                status_text: "Internal Server Error".into(),
                response_body: None,
            }),
            cleanup: TransactionError::RollbackUncertain {
                datasource: "pg".into(),
            },
            outcome: TransactionOutcome::Committed,
        };
        assert!(
            !(config.policies[0].matches)(&wrapped_out_of_range),
            "a wrapped HttpOperationFailed 500 primary must not match 400-499"
        );
    }

    #[test]
    fn status_only_clause_passes_the_empty_clause_gate() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: None,
                message_contains: None,
                status_range: Some("400-499".into()),
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("a status_range-only clause must pass the empty-clause gate");

        assert_eq!(
            config.policies.len(),
            1,
            "a status_range-only clause yields one policy"
        );
    }

    #[test]
    fn code_plus_status_range_clause_never_matches_http() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: None,
                message_contains: None,
                status_range: Some("400-499".into()),
                code: Some("ORDER_NOT_FOUND".into()),
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 1, "one clause yields one policy");
        let http_not_found = CamelError::HttpOperationFailed {
            method: "GET".into(),
            url: "http://x".into(),
            status_code: 404,
            status_text: "Not Found".into(),
            response_body: None,
        };
        assert!(
            !(config.policies[0].matches)(&http_not_found),
            "a clause with both code and status_range must not match \
             HttpOperationFailed (code requires Business)"
        );
    }

    #[test]
    fn on_exception_message_contains_sees_the_primary_message() {
        use camel_api::transaction::{TransactionError, TransactionOutcome};

        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: None,
                message_contains: Some("timed out after 30 ms".into()),
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 1);
        let cleanup = || {
            (
                TransactionError::RollbackUncertain {
                    datasource: "pg".into(),
                },
                TransactionOutcome::Detached,
            )
        };

        let (cleanup_error, outcome) = cleanup();
        let wrapped = CamelError::Transaction(TransactionError::Timeout {
            datasource: "pg".into(),
            elapsed_ms: 30,
        })
        .with_cleanup(cleanup_error, outcome);
        assert!(
            (config.policies[0].matches)(&wrapped),
            "message_contains must see the primary's Display text"
        );

        let (cleanup_error, outcome) = cleanup();
        let other = CamelError::ProcessorError("other".into()).with_cleanup(cleanup_error, outcome);
        assert!(
            !(config.policies[0].matches)(&other),
            "message_contains must not match an unrelated wrapped primary"
        );

        // Primary-only rule: the cleanup text is not part of the matchable
        // message, so a needle found only there must not match.
        let cleanup_only = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: None,
                message_contains: Some("rollback on datasource 'pg' is uncertain".into()),
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");
        let (cleanup_error, outcome) = cleanup();
        let hidden = CamelError::ProcessorError("boom".into()).with_cleanup(cleanup_error, outcome);
        assert!(
            !(cleanup_only.policies[0].matches)(&hidden),
            "message_contains must not match cleanup-only text"
        );
    }

    /// Representative [`CamelError`] for one supported exception kind, built
    /// from the variant shape its `exception_kind_matches` arm expects.
    /// Panics on an unknown kind so a vocabulary entry added without a
    /// construction here fails loudly instead of silently falling through
    /// the matcher's catch-all `_ => false`.
    fn sample_error_for_kind(kind: &str) -> CamelError {
        use std::sync::Arc;

        match kind {
            "ComponentNotFound" => CamelError::ComponentNotFound("x".into()),
            "EndpointCreationFailed" => CamelError::EndpointCreationFailed("x".into()),
            "ProcessorError" => CamelError::ProcessorError("x".into()),
            "TypeConversionFailed" => CamelError::TypeConversionFailed("x".into()),
            "InvalidUri" => CamelError::InvalidUri("x".into()),
            "ChannelClosed" => CamelError::ChannelClosed,
            "RouteError" => CamelError::RouteError("x".into()),
            "Io" => CamelError::Io("x".into()),
            "DeadLetterChannelFailed" => CamelError::DeadLetterChannelFailed("x".into()),
            "CircuitOpen" => CamelError::CircuitOpen("x".into()),
            "HttpOperationFailed" => CamelError::HttpOperationFailed {
                method: "GET".into(),
                url: "u".into(),
                status_code: 500,
                status_text: "s".into(),
                response_body: None,
            },
            "ConsumerStopping" => CamelError::ConsumerStopping,
            "Config" => CamelError::Config("x".into()),
            "AlreadyConsumed" => CamelError::AlreadyConsumed,
            "StreamLimitExceeded" => CamelError::StreamLimitExceeded(1),
            "Unauthenticated" => CamelError::Unauthenticated("x".into()),
            "Unauthorized" => CamelError::Unauthorized("x".into()),
            "AuthProviderUnavailable" => CamelError::AuthProviderUnavailable("x".into()),
            "UnsupportedMediaType" => CamelError::UnsupportedMediaType {
                consumed: "text/plain".into(),
                declared: "application/json".into(),
            },
            "NotAcceptable" => CamelError::NotAcceptable {
                accept: "application/xml".into(),
                produced: "application/json".into(),
            },
            "ProcessorErrorWithSource" => {
                CamelError::ProcessorErrorWithSource("x".into(), Arc::new(DslTestSource))
            }
            "ValidationError" => CamelError::ValidationError("x".into()),
            "ExpressionFailed" => CamelError::ExpressionFailed {
                language: "rhai".into(),
                route_id: "r1".into(),
                step_id: "s1".into(),
                verb: "set_body".into(),
                class: camel_api::ExpressionErrorClass::Runtime,
                position: None,
                conversion: None,
                cause: None,
            },
            "Business" => CamelError::Business {
                code: "ORDER_NOT_FOUND".into(),
                kind: "not-found".into(),
                message: "m".into(),
                data: None,
            },
            "Transaction" => {
                CamelError::Transaction(camel_api::transaction::TransactionError::CommitFailed {
                    datasource: "pg".into(),
                    reason: "x".into(),
                })
            }
            _ => panic!("no sample error for supported kind '{kind}'"),
        }
    }

    /// Behavior-consistency pin (bd rc-06bbx): every kind accepted by
    /// `on_exceptions` must have a live `exception_kind_matches` arm — the
    /// matcher's catch-all `_ => false` would otherwise accept a future
    /// vocabulary entry that silently never matches. Also pins the
    /// intentionally unmatchable kinds (rc-5u8co) and the pseudo-kind
    /// "Stopped" (ADR-0024 arm removal) as absent from the vocabulary.
    #[test]
    fn every_supported_exception_kind_matches_some_error() {
        for kind in supported_exception_kinds() {
            let err = sample_error_for_kind(kind);
            assert!(
                exception_kind_matches(kind, &err),
                "supported kind '{kind}' must match its representative error"
            );
        }

        // Intentionally unmatchable, rejected as unknown kinds (rc-5u8co):
        // startup fail-fast (ConfigValidation, EndpointUri) and audited
        // control-plane-only (TemplateReload) variants. Named literals stay
        // explicit so a vocabulary promotion cannot slip through silently.
        assert!(!supported_exception_kinds().contains(&"ConfigValidation"));
        assert!(!exception_kind_matches(
            "ConfigValidation",
            &CamelError::ConfigValidation(
                camel_api::ConfigValidationError::ThrottlerMaxRequestsZero
            )
        ));
        assert!(!supported_exception_kinds().contains(&"EndpointUri"));
        assert!(!exception_kind_matches(
            "EndpointUri",
            &CamelError::EndpointUri(camel_api::EndpointUriError::MissingScheme)
        ));
        assert!(!supported_exception_kinds().contains(&"TemplateReload"));
        assert!(!exception_kind_matches(
            "TemplateReload",
            &CamelError::TemplateReload("x".into())
        ));
        // Pseudo-kind "Stopped" (ADR-0024): Stop is successful control flow,
        // so CamelError has no Stopped variant — only vocabulary absence can
        // be pinned.
        assert!(!supported_exception_kinds().contains(&"Stopped"));
    }

    #[test]
    fn test_compile_error_handler_http_error_kinds_match() {
        // rc-fu1of: the HTTP-relevant kinds (ValidationError → 400,
        // Unauthenticated → 401, Unauthorized → 403) must be matchable by
        // `kind:` clauses, not just by fragile message_contains.
        for (kind, err) in [
            (
                "ValidationError",
                CamelError::ValidationError("body".into()),
            ),
            (
                "Unauthenticated",
                CamelError::Unauthenticated("no token".into()),
            ),
            ("Unauthorized", CamelError::Unauthorized("forbidden".into())),
        ] {
            let config = compile_error_handler(DeclarativeErrorHandler {
                dead_letter_channel: None,
                retry: None,
                on_exceptions: Some(vec![DeclarativeOnException {
                    kind: Some(kind.into()),
                    message_contains: None,
                    status_range: None,
                    code: None,
                    retry: None,
                    steps: vec![],
                    handled: None,
                    continued: None,
                    handled_by: None,
                }]),
                use_original_message: false,
            })
            .expect("compile should succeed");

            assert_eq!(
                config.policies.len(),
                1,
                "kind {kind} should compile to one policy"
            );
            assert!(
                (config.policies[0].matches)(&err),
                "kind {kind} should match its CamelError variant"
            );
            assert!(
                !(config.policies[0].matches)(&CamelError::Io("other".into())),
                "kind {kind} should not match unrelated variants"
            );
        }
    }

    #[test]
    fn test_compile_error_handler_auth_provider_unavailable_matches() {
        // rc-2vm2y: AuthProviderUnavailable (auth-family sibling of
        // Unauthenticated/Unauthorized, 503-class via ws/gRPC transports)
        // must be matchable by `kind:` clauses. Note: `variant_name()`
        // aliases it to "ProcessorError" (spec §5.4, doTry catch-by-variant
        // compat) — on_exceptions matching is structural and must keep the
        // two kinds distinct.
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("AuthProviderUnavailable".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(
            config.policies.len(),
            1,
            "kind AuthProviderUnavailable should compile to one policy"
        );
        assert!(
            (config.policies[0].matches)(&CamelError::AuthProviderUnavailable("jwks down".into())),
            "kind AuthProviderUnavailable should match its CamelError variant"
        );
        assert!(
            !(config.policies[0].matches)(&CamelError::Io("other".into())),
            "kind AuthProviderUnavailable should not match unrelated variants"
        );

        // Alias pin: despite variant_name() aliasing AuthProviderUnavailable
        // to "ProcessorError", the ProcessorError kind must not catch it.
        let processor_config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("ProcessorError".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");
        assert!(
            !(processor_config.policies[0].matches)(&CamelError::AuthProviderUnavailable(
                "jwks down".into()
            )),
            "kind ProcessorError must not match AuthProviderUnavailable"
        );
    }

    #[test]
    fn test_compile_error_handler_unsupported_media_type_matches() {
        // rc-5u8co: UnsupportedMediaType (415-class) is raised in-pipeline
        // by the media negotiation gate (media.rs / content_negotiation.rs)
        // and reaches the route error handler — must be matchable by
        // `kind:` clauses.
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("UnsupportedMediaType".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(
            config.policies.len(),
            1,
            "kind UnsupportedMediaType should compile to one policy"
        );
        assert!(
            (config.policies[0].matches)(&CamelError::UnsupportedMediaType {
                consumed: "text/plain".into(),
                declared: "application/json".into(),
            }),
            "kind UnsupportedMediaType should match its CamelError variant"
        );
        assert!(
            !(config.policies[0].matches)(&CamelError::Io("other".into())),
            "kind UnsupportedMediaType should not match unrelated variants"
        );
    }

    #[test]
    fn test_compile_error_handler_not_acceptable_matches() {
        // rc-5u8co: NotAcceptable (406-class) is raised in-pipeline by the
        // media negotiation gate (media.rs) and reaches the route error
        // handler — must be matchable by `kind:` clauses.
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("NotAcceptable".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(
            config.policies.len(),
            1,
            "kind NotAcceptable should compile to one policy"
        );
        assert!(
            (config.policies[0].matches)(&CamelError::NotAcceptable {
                accept: "application/xml".into(),
                produced: "application/json".into(),
            }),
            "kind NotAcceptable should match its CamelError variant"
        );
        assert!(
            !(config.policies[0].matches)(&CamelError::Io("other".into())),
            "kind NotAcceptable should not match unrelated variants"
        );
    }

    #[test]
    fn test_compile_error_handler_processor_error_with_source_matches() {
        // rc-5u8co: ProcessorErrorWithSource is raised in-pipeline by
        // source-carrying producers (bean, exec, surrealdb). Own kind per
        // the rc-2vm2y alias-distinction precedent: variant_name() aliases
        // it to "ProcessorError" but on_exceptions matching is structural.
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("ProcessorErrorWithSource".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(
            config.policies.len(),
            1,
            "kind ProcessorErrorWithSource should compile to one policy"
        );
        assert!(
            (config.policies[0].matches)(&CamelError::ProcessorErrorWithSource(
                "exec failed".into(),
                std::sync::Arc::new(std::io::Error::other("boom")),
            )),
            "kind ProcessorErrorWithSource should match its CamelError variant"
        );
        assert!(
            !(config.policies[0].matches)(&CamelError::Io("other".into())),
            "kind ProcessorErrorWithSource should not match unrelated variants"
        );
    }

    #[test]
    fn test_compile_error_handler_processor_error_alias_distinction() {
        // rc-2vm2y precedent, rc-5u8co extension: variant_name() aliases
        // ProcessorErrorWithSource to "ProcessorError" (doTry
        // catch-by-variant compat), but on_exceptions matching is
        // structural — the alias must not extend to kind matching.
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("ProcessorError".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(
            config.policies.len(),
            1,
            "kind ProcessorError should compile to one policy"
        );
        assert!(
            !(config.policies[0].matches)(&CamelError::ProcessorErrorWithSource(
                "exec failed".into(),
                std::sync::Arc::new(std::io::Error::other("boom")),
            )),
            "kind ProcessorError must not match ProcessorErrorWithSource"
        );
        assert!(
            (config.policies[0].matches)(&CamelError::ProcessorError("plain".into())),
            "kind ProcessorError must still match CamelError::ProcessorError"
        );
    }

    #[test]
    fn test_compile_error_handler_unmatchable_kinds_still_rejected() {
        // rc-5u8co / rc-u5wt1: the startup fail-fast kinds (ConfigValidation,
        // EndpointUri, HostCapability) never reach the route error handler,
        // so they stay rejected as on_exceptions kinds. TemplateReload is
        // excluded by audit (control-plane-only raise sites), not deferred.
        // The unknown-kind error must name the rejected kind and list the
        // supported vocabulary.
        for kind in [
            "ConfigValidation",
            "EndpointUri",
            "HostCapability",
            "TemplateReload",
        ] {
            let result = compile_error_handler(DeclarativeErrorHandler {
                dead_letter_channel: None,
                retry: None,
                on_exceptions: Some(vec![DeclarativeOnException {
                    kind: Some(kind.into()),
                    message_contains: None,
                    status_range: None,
                    code: None,
                    retry: None,
                    steps: vec![],
                    handled: None,
                    continued: None,
                    handled_by: None,
                }]),
                use_original_message: false,
            });

            // ErrorHandlerConfig is not Debug, so expect_err is unavailable.
            let err = match result {
                Err(e) => e,
                Ok(_) => panic!("kind {kind}: unmatchable kinds must stay rejected"),
            };
            let display = err.to_string();
            assert!(
                display.contains(&format!("unknown exception kind '{kind}'")),
                "kind {kind}: error must name the rejected kind, got: {display}"
            );
            assert!(
                display.contains("supported kinds:"),
                "kind {kind}: error must list supported kinds, got: {display}"
            );
            let supported = display
                .split_once("supported kinds:")
                .map(|(_, list)| list)
                .unwrap_or("");
            assert!(
                supported
                    .split(", ")
                    .all(|entry| entry.trim_start() != kind),
                "kind {kind}: rejected kind must be absent from the supported list, got: {supported}"
            );
        }
    }

    #[test]
    fn endpoint_creation_failed_with_source_kind_value_rejected() {
        // sedamatch-4 regression pin: there is no distinct
        // "EndpointCreationFailedWithSource" kind value — it stays an
        // unknown kind; the endpoint-creation failure family is selected
        // via the "EndpointCreationFailed" kind value.
        let result = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("EndpointCreationFailedWithSource".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        });

        // ErrorHandlerConfig is not Debug, so expect_err is unavailable.
        let err = match result {
            Err(e) => e,
            Ok(_) => panic!("EndpointCreationFailedWithSource kind must stay rejected"),
        };
        let display = err.to_string();
        assert!(
            display.contains("unknown exception kind"),
            "error must name the unknown kind, got: {display}"
        );
        assert!(
            display.contains("supported kinds:"),
            "error must list supported kinds, got: {display}"
        );
    }

    #[test]
    fn test_compile_error_handler_message_contains_refines_kind_matching() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: Some("log:dlc".into()),
            retry: None,
            on_exceptions: Some(vec![
                DeclarativeOnException {
                    kind: Some("Io".into()),
                    message_contains: Some("validation".into()),
                    status_range: None,
                    code: None,
                    retry: Some(DeclarativeRedeliveryPolicy {
                        max_attempts: 1,
                        initial_delay_ms: 10,
                        multiplier: 2.0,
                        max_delay_ms: 100,
                        jitter_factor: 0.0,
                    }),
                    steps: vec![],
                    handled: None,
                    continued: None,
                    handled_by: Some("log:validation".into()),
                },
                DeclarativeOnException {
                    kind: Some("Io".into()),
                    message_contains: None,
                    status_range: None,
                    code: None,
                    retry: Some(DeclarativeRedeliveryPolicy {
                        max_attempts: 2,
                        initial_delay_ms: 10,
                        multiplier: 2.0,
                        max_delay_ms: 100,
                        jitter_factor: 0.0,
                    }),
                    steps: vec![],
                    handled: None,
                    continued: None,
                    handled_by: Some("log:io".into()),
                },
            ]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        let err = CamelError::Io("network reset".into());
        let first_matches = (config.policies[0].matches)(&err);
        let second_matches = (config.policies[1].matches)(&err);

        assert!(!first_matches);
        assert!(second_matches);
        assert_eq!(
            config.policies[0].handled_by.as_deref(),
            Some("log:validation")
        );
        assert_eq!(config.policies[1].handled_by.as_deref(), Some("log:io"));
        assert_eq!(config.dlc_uri.as_deref(), Some("log:dlc"));
    }

    #[test]
    fn compile_clause_level_handled_by_without_retry() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: Some("log:dlc".into()),
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("Io".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: Some(true),
                continued: None,
                handled_by: Some("log:io".into()),
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 1);
        assert_eq!(config.policies[0].handled_by.as_deref(), Some("log:io"));
        assert!(config.policies[0].retry.is_none());
    }

    #[test]
    fn compile_retry_composes_with_handled_by() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: Some("log:dlc".into()),
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("Io".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: Some(DeclarativeRedeliveryPolicy {
                    max_attempts: 2,
                    initial_delay_ms: 10,
                    multiplier: 2.0,
                    max_delay_ms: 100,
                    jitter_factor: 0.0,
                }),
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: Some("log:io".into()),
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 1);
        assert!(
            config.policies[0].retry.is_some(),
            "retry must compose with clause-level handled_by"
        );
        assert_eq!(
            config.policies[0].retry.as_ref().map(|p| p.max_attempts),
            Some(2)
        );
        assert_eq!(config.policies[0].handled_by.as_deref(), Some("log:io"));
    }

    #[test]
    fn compile_steps_plus_handled_by_is_typed_rejection() {
        let mut route = make_basic_route("direct:start", vec![]);
        route.error_handler = Some(DeclarativeErrorHandler {
            dead_letter_channel: Some("log:dlc".into()),
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("Io".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![DeclarativeStep::To(ToStepDef::new("log:out"))],
                handled: None,
                continued: None,
                handled_by: Some("log:io".into()),
            }]),
            use_original_message: false,
        });

        let err = compile_declarative_route(route)
            .err()
            .expect("steps + handled_by must be rejected");

        match err {
            CamelError::ConfigValidation(
                ConfigValidationError::OnExceptionStepsHandledByConflict,
            ) => {}
            other => panic!(
                "expected typed ConfigValidation(OnExceptionStepsHandledByConflict), got: {other:?}"
            ),
        }
    }

    #[test]
    fn test_compile_error_handler_message_contains_only_clause() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: None,
                message_contains: Some("validation".into()),
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 1);
        assert!((config.policies[0].matches)(&CamelError::ProcessorError(
            "validation failed".into()
        )));
        assert!(!(config.policies[0].matches)(&CamelError::ProcessorError(
            "other error".into()
        )));
    }

    #[test]
    fn test_compile_error_handler_on_exceptions_without_retry_builds_policy() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: Some("log:dlc".into()),
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("ConsumerStopping".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 1);
        assert!(config.policies[0].retry.is_none());
        assert!((config.policies[0].matches)(&CamelError::ConsumerStopping));
    }

    #[test]
    fn test_compile_error_handler_on_exception_with_steps() {
        let def = DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("RouteError".to_string()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![DeclarativeStep::Log(LogStepDef {
                    message: ValueSourceDef::Literal(Value::String("error".to_string())),
                    level: LogLevelDef::Info,
                })],
                handled: Some(true),
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        };
        let config = compile_error_handler(def).unwrap();
        assert_eq!(config.policies.len(), 1);
        assert!(config.policies[0].on_steps.is_some());
        assert_eq!(
            config.policies[0].disposition,
            camel_api::error_handler::ExceptionDisposition::Handled
        );
    }

    #[test]
    fn test_compile_error_handler_handled_without_steps_maps_to_handled() {
        let def = DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("RouteError".to_string()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: Some(true),
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        };
        let config = compile_error_handler(def).expect("compile should succeed");
        assert_eq!(
            config.policies[0].disposition,
            camel_api::error_handler::ExceptionDisposition::Handled
        );
    }

    #[test]
    fn test_compile_continued_true_maps_to_continued_disposition() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("ProcessorError".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: Some(true),
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");
        assert_eq!(
            config.policies[0].disposition,
            camel_api::error_handler::ExceptionDisposition::Continued
        );
    }

    #[test]
    fn test_compile_handled_and_continued_both_true_errors() {
        let result = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("ProcessorError".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: Some(true),
                continued: Some(true),
                handled_by: None,
            }]),
            use_original_message: false,
        });
        assert!(result.is_err());
    }

    #[test]
    fn test_compile_handled_true_with_continued_false_maps_to_handled() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("ProcessorError".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: Some(true),
                continued: Some(false),
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");
        assert_eq!(
            config.policies[0].disposition,
            camel_api::error_handler::ExceptionDisposition::Handled
        );
    }

    #[test]
    fn test_compile_neither_handled_nor_continued_maps_to_propagate() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some("ProcessorError".into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");
        assert_eq!(
            config.policies[0].disposition,
            camel_api::error_handler::ExceptionDisposition::Propagate
        );
    }

    #[test]
    fn test_exception_kind_matches_all_supported_variants() {
        assert!(exception_kind_matches(
            "ComponentNotFound",
            &CamelError::ComponentNotFound("x".into())
        ));
        assert!(exception_kind_matches(
            "EndpointCreationFailed",
            &CamelError::EndpointCreationFailed("x".into())
        ));
        assert!(exception_kind_matches(
            "ProcessorError",
            &CamelError::ProcessorError("x".into())
        ));
        assert!(exception_kind_matches(
            "TypeConversionFailed",
            &CamelError::TypeConversionFailed("x".into())
        ));
        assert!(exception_kind_matches(
            "InvalidUri",
            &CamelError::InvalidUri("x".into())
        ));
        assert!(exception_kind_matches(
            "ChannelClosed",
            &CamelError::ChannelClosed
        ));
        assert!(exception_kind_matches(
            "RouteError",
            &CamelError::RouteError("x".into())
        ));
        assert!(exception_kind_matches("Io", &CamelError::Io("x".into())));
        assert!(exception_kind_matches(
            "DeadLetterChannelFailed",
            &CamelError::DeadLetterChannelFailed("x".into())
        ));
        assert!(exception_kind_matches(
            "CircuitOpen",
            &CamelError::CircuitOpen("x".into())
        ));
        assert!(exception_kind_matches(
            "HttpOperationFailed",
            &CamelError::HttpOperationFailed {
                method: "GET".into(),
                url: "https://example.com".into(),
                status_code: 500,
                status_text: "boom".into(),
                response_body: None,
            }
        ));
        assert!(exception_kind_matches(
            "Config",
            &CamelError::Config("x".into())
        ));
        assert!(exception_kind_matches(
            "AlreadyConsumed",
            &CamelError::AlreadyConsumed
        ));
        assert!(exception_kind_matches(
            "StreamLimitExceeded",
            &CamelError::StreamLimitExceeded(1)
        ));
        assert!(!exception_kind_matches(
            "NoSuchKind",
            &CamelError::ConsumerStopping
        ));
    }

    #[test]
    fn dsl_literal_lowerings_are_classified() {
        use camel_api::HostRequirements;

        fn assert_classified_pure(step: DeclarativeStep, label: &str) {
            let compiled = compile_declarative_step(step).expect(label);
            let BuilderStep::Classified(cp) = &compiled else {
                panic!("{label} must lower to BuilderStep::Classified, got: {compiled:?}");
            };
            assert_eq!(
                cp.requirements(),
                &HostRequirements::none(),
                "{label} is a built-in literal lowering: it must declare needing nothing"
            );
        }

        assert_classified_pure(
            DeclarativeStep::Log(LogStepDef::info("literal log")),
            "log literal",
        );
        assert_classified_pure(
            DeclarativeStep::ConvertBodyTo(BodyTypeDef::Json),
            "convert_body_to",
        );
        assert_classified_pure(
            DeclarativeStep::StreamCache(StreamCacheStepDef { threshold: None }),
            "stream_cache",
        );
        assert_classified_pure(
            DeclarativeStep::ContentNegotiation(ContentNegotiationStepDef {
                consumes: "application/json".into(),
                produces: "application/json".into(),
                check_content_type: true,
            }),
            "content negotiation",
        );

        // set_body/set_header/throw literal forms are declarative carriers in
        // the DSL, not processor lowerings: their literal value source needs
        // nothing when the walk visits it (SPEC R3), and the DSL never builds
        // their processor. They stay declarative here.
        let set_body = compile_declarative_step(DeclarativeStep::SetBody(SetBodyStepDef {
            value: ValueSourceDef::Literal(serde_json::json!("literal body")),
        }))
        .expect("set_body literal");
        assert!(
            matches!(
                &set_body,
                BuilderStep::DeclarativeSetBody {
                    value: ValueSourceDef::Literal(_)
                }
            ),
            "set_body literal must stay a declarative carrier, got: {set_body:?}"
        );

        let set_header = compile_declarative_step(DeclarativeStep::SetHeader(
            SetHeaderStepDef::literal("X-Literal", "v"),
        ))
        .expect("set_header literal");
        assert!(
            matches!(
                &set_header,
                BuilderStep::DeclarativeSetHeader {
                    value: ValueSourceDef::Literal(_),
                    ..
                }
            ),
            "set_header literal must stay a declarative carrier, got: {set_header:?}"
        );

        let throw = compile_declarative_step(DeclarativeStep::Throw(ThrowStepDef {
            code: "E_LITERAL".into(),
            kind: None,
            message: Some(ValueSourceDef::Literal(serde_json::json!("literal boom"))),
            data: Some(serde_json::json!({"detail": "literal"})),
        }))
        .expect("throw literal");
        assert!(
            matches!(
                &throw,
                BuilderStep::DeclarativeThrow {
                    message: Some(ValueSourceDef::Literal(_)),
                    ..
                }
            ),
            "throw literal must stay a declarative carrier, got: {throw:?}"
        );
    }

    #[test]
    fn dsl_marshal_stays_unclassified() {
        // Data formats load descriptors through code the DSL cannot see into,
        // so marshal/unmarshal are Opaque (Unknown) — never vouched pure.
        for (label, step) in [
            (
                "marshal",
                DeclarativeStep::Marshal(DataFormatDef {
                    format: "json".to_string(),
                    schema: None,
                    config: None,
                    request_borne: false,
                }),
            ),
            (
                "response marshal",
                DeclarativeStep::ResponseMarshal(DataFormatDef {
                    format: "json".to_string(),
                    schema: None,
                    config: None,
                    request_borne: false,
                }),
            ),
            (
                "unmarshal",
                DeclarativeStep::Unmarshal(DataFormatDef {
                    format: "xml".to_string(),
                    schema: None,
                    config: None,
                    request_borne: false,
                }),
            ),
        ] {
            let compiled = compile_declarative_step(step).expect(label);
            assert!(
                matches!(
                    &compiled,
                    BuilderStep::Processor(camel_api::OpaqueProcessor(_))
                ),
                "{label} must stay an unclassified BuilderStep::Processor, got: {compiled:?}"
            );
        }

        // The protobuf data format loads compiled descriptors through code the
        // DSL cannot see into, so it is the explicit exception to the
        // pure-lowering rule: both directions stay Unknown (design.md:177-178).
        #[cfg(feature = "protobuf")]
        for (label, step) in [
            (
                "protobuf marshal",
                DeclarativeStep::Marshal(DataFormatDef {
                    format: format!("protobuf:{}#helloworld.HelloRequest", proto_fixture_path()),
                    schema: None,
                    config: None,
                    request_borne: false,
                }),
            ),
            (
                "protobuf unmarshal",
                DeclarativeStep::Unmarshal(DataFormatDef {
                    format: format!("protobuf:{}#helloworld.HelloReply", proto_fixture_path()),
                    schema: None,
                    config: None,
                    request_borne: false,
                }),
            ),
        ] {
            let compiled = compile_declarative_step(step).expect(label);
            assert!(
                matches!(
                    &compiled,
                    BuilderStep::Processor(camel_api::OpaqueProcessor(_))
                ),
                "{label} must stay an unclassified BuilderStep::Processor, got: {compiled:?}"
            );
        }
    }

    #[tokio::test]
    async fn inline_handler_runs_the_literal_step() {
        // The inline-handler composition keeps classified processors too: a
        // literal step (now Classified) inside `on_exceptions` still runs.
        let yaml = r#"
routes:
  - id: "eh-literal"
    from: "direct:start"
    error_handler:
      on_exceptions:
        - kind: "Io"
          handled: true
          steps:
            - convert_body_to: "json"
"#;
        let routes =
            crate::yaml::parse_yaml(yaml).expect("error-handler YAML must parse + compile");
        let config = routes[0]
            .error_handler_config()
            .expect("route must carry its error handler");
        let pipeline = config
            .policies
            .first()
            .and_then(|policy| policy.on_steps.as_ref())
            .expect("the literal inline step must survive composition")
            .clone_inner();

        use tower::ServiceExt;
        let exchange = camel_api::Exchange::new(camel_api::Message::new(camel_api::Body::Text(
            r#"{"ok":true}"#.to_string(),
        )));
        let out = pipeline
            .oneshot(exchange)
            .await
            .expect("the inline literal step must run");
        assert!(
            matches!(out.input.body, camel_api::Body::Json(_)),
            "convert_body_to in the inline handler must convert the body, got: {:?}",
            out.input.body
        );
    }

    #[test]
    fn compile_marshal_json_to_processor() {
        let step = DeclarativeStep::Marshal(DataFormatDef {
            format: "json".to_string(),
            schema: None,
            config: None,
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(result.is_ok());
        assert!(matches!(result.unwrap(), BuilderStep::Processor(_)));
    }

    #[test]
    fn compile_unmarshal_xml_to_processor() {
        let step = DeclarativeStep::Unmarshal(DataFormatDef {
            format: "xml".to_string(),
            schema: None,
            config: None,
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(result.is_ok());
        assert!(matches!(result.unwrap(), BuilderStep::Processor(_)));
    }

    #[tokio::test]
    async fn binding_seam_compiles_to_reclassifying_unmarshal() {
        // ADR-0096: the binding-injected unmarshal is the request-borne seam.
        // A REST POST with `binding: json` lowers to
        // [ContentNegotiation, Unmarshal(json), ...]; the compiled unmarshal
        // must reclassify a format conversion failure to ValidationError.
        let yaml = r#"
rest:
  - host: 0.0.0.0
    port: 8080
    path: /api/users
    operations:
      - method: POST
        operation_id: createUser
        consumes: application/json
        produces: application/json
        to: direct:createUser
"#;
        let routes = crate::yaml::parse_yaml(yaml).expect("REST YAML must parse + compile");
        assert_eq!(routes.len(), 1, "expected exactly one lowered route");
        let steps = routes[0].steps();
        let BuilderStep::Processor(op) = &steps[1] else {
            panic!("expected the binding unmarshal processor at index 1, got: {steps:?}");
        };

        use tower::ServiceExt;

        let exchange = camel_api::Exchange::new(camel_api::Message::new(camel_api::Body::Text(
            "not json".to_string(),
        )));
        let err =
            op.0.clone()
                .oneshot(exchange)
                .await
                .expect_err("malformed JSON must fail the binding unmarshal");
        match err {
            CamelError::ValidationError(msg) => assert!(
                msg.contains("request body rejected"),
                "the binding seam must reclassify the format failure, got: {msg:?}"
            ),
            other => panic!("expected ValidationError from the request-borne seam, got: {other:?}"),
        }
    }

    /// Real binding-seam error (Task 5.1): compile a `binding: json` POST
    /// and drive its injected unmarshal with a malformed body.
    async fn binding_seam_error() -> CamelError {
        let yaml = r#"
rest:
  - host: 0.0.0.0
    port: 8080
    path: /api/seam-kind
    operations:
      - method: POST
        operation_id: seamKind
        binding: json
        consumes: application/json
        produces: application/json
        to: direct:seamKind
"#;
        let routes = crate::yaml::parse_yaml(yaml).expect("REST YAML must parse + compile");
        assert_eq!(routes.len(), 1, "expected exactly one lowered route");
        let steps = routes[0].steps();
        let BuilderStep::Processor(op) = &steps[1] else {
            panic!("expected the binding unmarshal processor at index 1, got: {steps:?}");
        };

        use tower::ServiceExt;

        op.0.clone()
            .oneshot(camel_api::Exchange::new(camel_api::Message::new(
                camel_api::Body::Text("not json".to_string()),
            )))
            .await
            .expect_err("malformed JSON must fail the binding unmarshal")
    }

    /// Real authored mid-route error (Task 5.1): compile the REST route whose
    /// user steps are `set_body` then `unmarshal: json`, and drive the
    /// authored unmarshal at index 3 with pipeline data that is not JSON.
    async fn authored_mid_route_unmarshal_error() -> CamelError {
        let yaml = r#"
rest:
  - host: 0.0.0.0
    port: 8080
    path: /api/seam-authored
    operations:
      - method: POST
        operation_id: seamAuthored
        binding: json
        consumes: application/json
        produces: application/json
        steps:
          - set_body: "not json"
          - unmarshal: json
"#;
        let routes = crate::yaml::parse_yaml(yaml).expect("REST YAML must parse + compile");
        assert_eq!(routes.len(), 1, "expected exactly one lowered route");
        let steps = routes[0].steps();
        let BuilderStep::Processor(op) = &steps[3] else {
            panic!("expected the authored unmarshal processor at index 3, got: {steps:?}");
        };

        use tower::ServiceExt;

        op.0.clone()
            .oneshot(camel_api::Exchange::new(camel_api::Message::new(
                camel_api::Body::Text("not json".to_string()),
            )))
            .await
            .expect_err("non-JSON pipeline data must fail the authored unmarshal")
    }

    /// Compile a single `on_exceptions` clause with `kind` and no steps, then
    /// evaluate its policy predicate. REST blocks cannot author
    /// `error_handler` (`deny_unknown_fields`, lowering sets `None`) and the
    /// shared e2e rig never executes route policies, so the compiled-policy
    /// predicate is the executable surface for handler-kind matching.
    fn policy_matches_for_kind(kind: &str, err: &CamelError) -> bool {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                kind: Some(kind.into()),
                message_contains: None,
                status_range: None,
                code: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(
            config.policies.len(),
            1,
            "kind {kind} should compile to one policy"
        );
        (config.policies[0].matches)(err)
    }

    #[tokio::test]
    async fn error_handler_kind_at_binding_seam() {
        // ADR-0096: the binding seam reclassifies to ValidationError, so an
        // ingress TypeConversionFailed policy stops firing for seam failures
        // while a ValidationError policy covers them.
        let err = binding_seam_error().await;
        assert!(
            matches!(err, CamelError::ValidationError(_)),
            "the binding seam must surface ValidationError, got: {err:?}"
        );
        assert!(
            !policy_matches_for_kind("TypeConversionFailed", &err),
            "a TypeConversionFailed policy must not match the binding-seam failure"
        );
        assert!(
            policy_matches_for_kind("ValidationError", &err),
            "a ValidationError policy must match the binding-seam failure"
        );
    }

    #[tokio::test]
    async fn validation_error_handler_matches_binding_seam() {
        // Positive pin: the compiled binding-seam failure is matched by a
        // ValidationError policy. Policy steps stay empty; only the predicate
        // is exercised.
        let err = binding_seam_error().await;
        assert!(
            policy_matches_for_kind("ValidationError", &err),
            "a ValidationError policy must match the compiled binding-seam failure"
        );
    }

    #[tokio::test]
    async fn mid_route_failure_matches_type_conversion_handler() {
        // The kind vocabulary itself is unchanged: an authored mid-route
        // unmarshal keeps TypeConversionFailed and its ingress policy still
        // fires. This positive pin may pass immediately — the authored route
        // compiles unchanged on main.
        let err = authored_mid_route_unmarshal_error().await;
        assert!(
            matches!(err, CamelError::TypeConversionFailed(_)),
            "an authored mid-route unmarshal must keep TypeConversionFailed, got: {err:?}"
        );
        assert!(
            policy_matches_for_kind("TypeConversionFailed", &err),
            "a TypeConversionFailed policy must match the authored mid-route failure"
        );
    }

    #[test]
    fn compile_marshal_unknown_format_returns_error() {
        let step = DeclarativeStep::Marshal(DataFormatDef {
            format: "avro".to_string(),
            schema: None,
            config: None,
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(result.is_err());
    }

    #[test]
    fn compile_unmarshal_unknown_format_returns_error() {
        let step = DeclarativeStep::Unmarshal(DataFormatDef {
            format: "protobuf".to_string(),
            schema: None,
            config: None,
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(result.is_err());
    }

    #[cfg(feature = "protobuf")]
    fn proto_fixture_path() -> String {
        "tests/helloworld.proto".to_string()
    }

    #[cfg(feature = "protobuf")]
    #[test]
    fn compile_marshal_protobuf_to_processor() {
        let step = DeclarativeStep::Marshal(DataFormatDef {
            format: format!("protobuf:{}#helloworld.HelloRequest", proto_fixture_path()),
            schema: None,
            config: None,
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(
            result.is_ok(),
            "protobuf marshal should resolve: {:?}",
            result
        );
    }

    #[cfg(feature = "protobuf")]
    #[test]
    fn compile_unmarshal_protobuf_to_processor() {
        let step = DeclarativeStep::Unmarshal(DataFormatDef {
            format: format!("protobuf:{}#helloworld.HelloReply", proto_fixture_path()),
            schema: None,
            config: None,
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(
            result.is_ok(),
            "protobuf unmarshal should resolve: {:?}",
            result
        );
    }

    #[cfg(feature = "protobuf")]
    #[test]
    fn compile_marshal_protobuf_bad_format() {
        let step = DeclarativeStep::Marshal(DataFormatDef {
            format: "protobuf:missing.proto#nonexistent".to_string(),
            schema: None,
            config: None,
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(result.is_err());
    }

    #[test]
    fn compile_marshal_with_schema_is_rejected() {
        // Review finding I4: DataFormatDef.schema is meaningful only for
        // Unmarshal. Marshal is a serialisation step — it has nothing to
        // validate, so a `Some(_)` schema would be silently discarded. We
        // reject the construct outright with a clear message pointing the
        // author to the right step.
        let step = DeclarativeStep::Marshal(DataFormatDef {
            format: "json".to_string(),
            schema: Some(serde_json::json!({
                "type": "object",
                "required": ["name"]
            })),
            config: None,
            request_borne: false,
        });
        let err = compile_declarative_step(step)
            .expect_err("Marshal with schema must be rejected at compile time");
        let msg = err.to_string();
        assert!(
            msg.contains("marshal step does not support 'schema'"),
            "error should mention schema is unsupported on marshal, got: {msg}"
        );
        assert!(
            msg.contains("unmarshal"),
            "error should point the author to unmarshal, got: {msg}"
        );
    }

    #[test]
    fn compile_marshal_without_schema_still_succeeds() {
        // Regression guard: the rejection arm must not catch the None case.
        let step = DeclarativeStep::Marshal(DataFormatDef {
            format: "json".to_string(),
            schema: None,
            config: None,
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(
            result.is_ok(),
            "marshal with no schema should compile, got: {result:?}"
        );
    }

    #[test]
    fn compile_response_marshal_json_to_processor() {
        let step = DeclarativeStep::ResponseMarshal(DataFormatDef {
            format: "json".to_string(),
            schema: None,
            config: None,
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(
            matches!(result, Ok(BuilderStep::Processor(_))),
            "response marshal must compile to a processor, got {result:?}"
        );
    }

    #[tokio::test]
    async fn compile_response_marshal_wraps_xml_multi_root_error() {
        // Guards the compile wiring: a silent switch from `for_response` back
        // to `new` would leave the suite green while response-side failures
        // regressed from 500 to 400.
        let step = DeclarativeStep::ResponseMarshal(DataFormatDef {
            format: "xml".to_string(),
            schema: None,
            config: None,
            request_borne: false,
        });
        let BuilderStep::Processor(op) =
            compile_declarative_step(step).expect("compile response marshal")
        else {
            panic!("expected a processor step");
        };
        let camel_api::OpaqueProcessor(processor) = op;

        use tower::ServiceExt;
        let exchange = camel_api::Exchange::new(camel_api::Message::new(camel_api::Body::Json(
            serde_json::json!({"a": 1, "b": 2}),
        )));
        let err = processor
            .oneshot(exchange)
            .await
            .expect_err("xml multi-root must fail response marshal");
        match &err {
            CamelError::ProcessorErrorWithSource(msg, _) => assert!(
                msg.contains("response marshal failed"),
                "message must name the response-side failure, got {msg:?}"
            ),
            other => panic!("expected ProcessorErrorWithSource, got {other:?}"),
        }
        assert_eq!(err.variant_name(), "ProcessorError");
    }

    #[test]
    fn compile_response_marshal_rejects_schema() {
        let step = DeclarativeStep::ResponseMarshal(DataFormatDef {
            format: "json".to_string(),
            schema: Some(serde_json::json!({ "type": "object" })),
            config: None,
            request_borne: false,
        });
        let err = compile_declarative_step(step)
            .expect_err("ResponseMarshal with schema must be rejected at compile time");
        match err {
            CamelError::RouteError(msg) => assert!(
                msg.contains("does not support 'schema'"),
                "error should mention schema is unsupported on marshal, got: {msg}"
            ),
            other => panic!("expected CamelError::RouteError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn compile_authored_marshal_xml_multi_root_is_type_conversion_failed() {
        // Step-side Marshal keeps the raw TypeConversionFailed (→ 400).
        let BuilderStep::Processor(op) =
            compile_declarative_step(DeclarativeStep::Marshal(DataFormatDef {
                format: "xml".to_string(),
                schema: None,
                config: None,
                request_borne: false,
            }))
            .expect("authored marshal(xml) must compile")
        else {
            panic!("expected a processor step");
        };
        let camel_api::OpaqueProcessor(processor) = op;

        use tower::ServiceExt;
        let mut exchange = camel_api::Exchange::new(camel_api::Message::default());
        exchange.input.body = camel_api::Body::Json(serde_json::json!({"a": 1, "b": 2}));
        let result = processor.oneshot(exchange).await;
        assert!(
            matches!(result, Err(CamelError::TypeConversionFailed(_))),
            "authored Marshal must surface TypeConversionFailed, got {result:?}"
        );
    }

    #[test]
    fn response_marshal_error_does_not_match_type_conversion_kind() {
        let err = CamelError::ProcessorErrorWithSource(
            "response marshal failed (xml)".into(),
            std::sync::Arc::new(CamelError::TypeConversionFailed("two roots".into())),
        );

        let make = |kind: &str| {
            compile_error_handler(DeclarativeErrorHandler {
                dead_letter_channel: None,
                retry: None,
                on_exceptions: Some(vec![DeclarativeOnException {
                    kind: Some(kind.into()),
                    message_contains: None,
                    status_range: None,
                    code: None,
                    retry: None,
                    steps: vec![],
                    handled: None,
                    continued: None,
                    handled_by: None,
                }]),
                use_original_message: false,
            })
            .expect("compile should succeed")
        };

        let type_conversion = make("TypeConversionFailed");
        assert!(
            !(type_conversion.policies[0].matches)(&err),
            "a wrapped response marshal error must not match TypeConversionFailed"
        );

        let processor = make("ProcessorErrorWithSource");
        assert!(
            (processor.policies[0].matches)(&err),
            "a wrapped response marshal error must match ProcessorErrorWithSource"
        );
    }

    #[test]
    fn wrapped_response_marshal_error_variant_name_is_processor_error() {
        let err = CamelError::ProcessorErrorWithSource(
            "response marshal failed (xml)".into(),
            std::sync::Arc::new(CamelError::TypeConversionFailed("two roots".into())),
        );
        assert_eq!(err.variant_name(), "ProcessorError");
    }

    #[test]
    fn declarative_step_name_marshal() {
        let step = DeclarativeStep::Marshal(DataFormatDef {
            format: "json".to_string(),
            schema: None,
            config: None,
            request_borne: false,
        });
        assert_eq!(declarative_step_name(&step), "marshal");
    }

    #[test]
    fn declarative_step_name_unmarshal() {
        let step = DeclarativeStep::Unmarshal(DataFormatDef {
            format: "xml".to_string(),
            schema: None,
            config: None,
            request_borne: false,
        });
        assert_eq!(declarative_step_name(&step), "unmarshal");
    }

    #[test]
    fn compile_stream_cache_default() {
        let step = DeclarativeStep::StreamCache(StreamCacheStepDef { threshold: None });
        let result = compile_declarative_step(step);
        assert!(result.is_ok());
        assert!(matches!(result.unwrap(), BuilderStep::Classified(_)));
        assert_eq!(
            stream_cache_config(
                None,
                camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD
            )
            .threshold,
            camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD
        );
    }

    #[test]
    fn compile_stream_cache_with_threshold() {
        let threshold = 65536;
        let step = DeclarativeStep::StreamCache(StreamCacheStepDef {
            threshold: Some(threshold),
        });
        let result = compile_declarative_step(step);
        assert!(result.is_ok());
        assert_eq!(
            stream_cache_config(
                Some(threshold),
                camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD
            )
            .threshold,
            threshold
        );
    }

    #[test]
    fn declarative_step_name_stream_cache() {
        let step = DeclarativeStep::StreamCache(StreamCacheStepDef { threshold: None });
        assert_eq!(declarative_step_name(&step), "stream_cache");
    }

    #[test]
    fn compile_log_level_all_variants() {
        assert_eq!(compile_log_level(LogLevelDef::Trace), LogLevel::Trace);
        assert_eq!(compile_log_level(LogLevelDef::Debug), LogLevel::Debug);
        assert_eq!(compile_log_level(LogLevelDef::Info), LogLevel::Info);
        assert_eq!(compile_log_level(LogLevelDef::Warn), LogLevel::Warn);
        assert_eq!(compile_log_level(LogLevelDef::Error), LogLevel::Error);
    }

    #[test]
    fn compile_log_message_literal_string() {
        let msg = ValueSourceDef::Literal(serde_json::Value::String("hello".into()));
        assert_eq!(compile_log_message(msg).unwrap(), "hello");
    }

    #[test]
    fn compile_log_message_literal_number() {
        let msg = ValueSourceDef::Literal(serde_json::json!(42));
        assert_eq!(compile_log_message(msg).unwrap(), "42");
    }

    #[test]
    fn compile_log_message_expression_simple() {
        let msg = ValueSourceDef::Expression(LanguageExpressionDef {
            language: "simple".into(),
            source: "${body}".into(),
        });
        assert_eq!(compile_log_message(msg).unwrap(), "${body}");
    }

    #[test]
    fn compile_log_message_expression_non_simple_rejected() {
        let msg = ValueSourceDef::Expression(LanguageExpressionDef {
            language: "rhai".into(),
            source: "1+1".into(),
        });
        let err = compile_log_message(msg).expect_err("non-simple log expression must be rejected");
        let message = err.to_string();
        assert!(
            message.contains("log.message"),
            "error must name log.message, got: {message}"
        );
        assert!(
            message.contains("allowed languages: simple"),
            "error must name the allowed language set, got: {message}"
        );
        assert!(
            message.contains("rhai"),
            "error must name the offending language, got: {message}"
        );
    }

    #[test]
    fn compile_log_message_unregistered_language_rejected() {
        let msg = ValueSourceDef::Expression(LanguageExpressionDef {
            language: "no-such-language".into(),
            source: "x".into(),
        });
        let err = compile_log_message(msg).expect_err("unregistered log language must be rejected");
        let message = err.to_string();
        assert!(
            message.contains("log.message"),
            "error must name log.message, got: {message}"
        );
        assert!(
            message.contains("allowed languages: simple"),
            "error must name the allowed language set, got: {message}"
        );
        assert!(
            message.contains("no-such-language"),
            "error must name the offending language, got: {message}"
        );
    }

    #[test]
    fn compile_log_message_simple_still_passes() {
        let msg = ValueSourceDef::Expression(LanguageExpressionDef {
            language: "simple".into(),
            source: "Got ${header.h}".into(),
        });
        assert_eq!(compile_log_message(msg).unwrap(), "Got ${header.h}");
    }

    #[test]
    fn canonical_route_with_js_log_message_fails_conversion() {
        let yaml = r#"
routes:
  - id: "log-js-canonical"
    from: "direct:start"
    steps:
      - log:
          message:
            js: "exchange.id"
"#;
        let json = r#"{"routes":[{"id":"log-js-canonical","from":"direct:start","steps":[{"log":{"message":{"js":"exchange.id"}}}]}]}"#;

        for routes in [
            crate::yaml::parse_yaml_to_declarative(yaml).expect("yaml must parse"),
            crate::json::parse_json_to_declarative(json).expect("json must parse"),
        ] {
            assert_eq!(routes.len(), 1);
            let route = routes.into_iter().next().expect("one route");
            let err = compile_declarative_route_to_canonical(route, false)
                .expect_err("js log message must fail canonical conversion");
            assert!(
                matches!(&err, CamelError::RouteError(_)),
                "expected CamelError::RouteError, got: {err:?}"
            );
            let message = err.to_string();
            assert!(
                message.contains("log.message"),
                "error must name log.message, got: {message}"
            );
            assert!(
                message.contains("allowed languages: simple"),
                "error must name the allowed language set, got: {message}"
            );
            assert!(
                message.contains("js"),
                "error must name the offending language, got: {message}"
            );
        }
    }

    #[test]
    fn canonical_route_with_minijinja_log_message_fails_conversion() {
        let yaml = r#"
routes:
  - id: "log-minijinja-canonical"
    from: "direct:start"
    steps:
      - log:
          message:
            minijinja: "{{ body }}"
"#;
        let json = r#"{"routes":[{"id":"log-minijinja-canonical","from":"direct:start","steps":[{"log":{"message":{"minijinja":"{{ body }}"}}}]}]}"#;

        for routes in [
            crate::yaml::parse_yaml_to_declarative(yaml).expect("yaml must parse"),
            crate::json::parse_json_to_declarative(json).expect("json must parse"),
        ] {
            assert_eq!(routes.len(), 1);
            let route = routes.into_iter().next().expect("one route");
            let err = compile_declarative_route_to_canonical(route, false)
                .expect_err("minijinja log message must fail canonical conversion");
            assert!(
                matches!(&err, CamelError::RouteError(_)),
                "expected CamelError::RouteError, got: {err:?}"
            );
            let message = err.to_string();
            assert!(
                message.contains("log.message"),
                "error must name log.message, got: {message}"
            );
            assert!(
                message.contains("allowed languages: simple"),
                "error must name the allowed language set, got: {message}"
            );
            assert!(
                message.contains("minijinja"),
                "error must name the offending language, got: {message}"
            );
        }
    }

    #[test]
    fn canonical_route_with_rhai_log_message_fails_conversion() {
        let yaml = r#"
routes:
  - id: "log-rhai-canonical"
    from: "direct:start"
    steps:
      - log:
          message:
            rhai: "1 + 1"
"#;
        let routes = crate::yaml::parse_yaml_to_declarative(yaml).expect("yaml must parse");
        assert_eq!(routes.len(), 1);
        let route = routes.into_iter().next().expect("one route");
        let err = compile_declarative_route_to_canonical(route, false)
            .expect_err("rhai log message must fail canonical conversion");
        assert!(
            matches!(&err, CamelError::RouteError(_)),
            "expected CamelError::RouteError, got: {err:?}"
        );
        let message = err.to_string();
        assert!(
            message.contains("log.message"),
            "error must name log.message, got: {message}"
        );
        assert!(
            message.contains("allowed languages: simple"),
            "error must name the allowed language set, got: {message}"
        );
        assert!(
            message.contains("rhai"),
            "error must name the offending language, got: {message}"
        );
    }

    #[test]
    fn canonical_route_with_unregistered_log_message_language_fails_conversion() {
        let yaml = r#"
routes:
  - id: "log-unregistered-canonical"
    from: "direct:start"
    steps:
      - log:
          message:
            language: "no-such-language"
            source: "x"
"#;
        let routes = crate::yaml::parse_yaml_to_declarative(yaml).expect("yaml must parse");
        assert_eq!(routes.len(), 1);
        let route = routes.into_iter().next().expect("one route");
        let err = compile_declarative_route_to_canonical(route, false)
            .expect_err("unregistered log language must fail canonical conversion");
        assert!(
            matches!(&err, CamelError::RouteError(_)),
            "expected CamelError::RouteError, got: {err:?}"
        );
        let message = err.to_string();
        assert!(
            message.contains("log.message"),
            "error must name log.message, got: {message}"
        );
        assert!(
            message.contains("allowed languages: simple"),
            "error must name the allowed language set, got: {message}"
        );
        assert!(
            message.contains("no-such-language"),
            "error must name the offending language, got: {message}"
        );
    }

    #[test]
    fn canonical_route_with_bare_string_log_converts() {
        let yaml = r#"
routes:
  - id: "log-bare-string"
    from: "direct:start"
    steps:
      - log: "Got ${header.h}"
"#;
        let routes = crate::yaml::parse_yaml_to_declarative(yaml).expect("yaml must parse");
        assert_eq!(routes.len(), 1);
        let route = routes.into_iter().next().expect("one route");
        let (spec, _) = compile_declarative_route_to_canonical(route, false)
            .expect("bare string log must convert");
        match &spec.steps[0] {
            CanonicalStepSpec::Log { message } => assert_eq!(message, "Got ${header.h}"),
            other => panic!("expected CanonicalStepSpec::Log, got: {other:?}"),
        }
    }

    #[test]
    fn canonical_route_with_wrapped_simple_log_converts() {
        let yaml = r#"
routes:
  - id: "log-wrapped-simple"
    from: "direct:start"
    steps:
      - log:
          message:
            simple: "Got ${header.h}"
"#;
        let routes = crate::yaml::parse_yaml_to_declarative(yaml).expect("yaml must parse");
        assert_eq!(routes.len(), 1);
        let route = routes.into_iter().next().expect("one route");
        let (spec, _) = compile_declarative_route_to_canonical(route, false)
            .expect("wrapped simple log must convert");
        match &spec.steps[0] {
            CanonicalStepSpec::Log { message } => assert_eq!(message, "Got ${header.h}"),
            other => panic!("expected CanonicalStepSpec::Log, got: {other:?}"),
        }
    }

    #[test]
    fn declarative_step_name_all_variants() {
        assert_eq!(
            declarative_step_name(&DeclarativeStep::To(ToStepDef::new("x"))),
            "to"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Log(LogStepDef::info("x"))),
            "log"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::SetHeader(SetHeaderStepDef::literal(
                "k", "v"
            ))),
            "set_header"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::SetBody(SetBodyStepDef {
                value: ValueSourceDef::Literal(serde_json::json!("x"))
            })),
            "set_body"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Filter(FilterStepDef {
                predicate: LanguageExpressionDef {
                    language: "simple".into(),
                    source: "true".into()
                },
                steps: vec![]
            })),
            "filter"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Choice(ChoiceStepDef {
                whens: vec![],
                otherwise: None
            })),
            "choice"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Split(SplitStepDef {
                expression: SplitExpressionDef::BodyLines,
                aggregation: SplitAggregationDef::LastWins,
                parallel: false,
                parallel_limit: None,
                trace_item_threshold: None,
                stop_on_exception: false,
                steps: vec![]
            })),
            "split"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Aggregate(AggregateStepDef {
                header: "h".into(),
                correlation_key: None,
                completion_size: None,
                completion_timeout_ms: None,
                completion_predicate: None,
                strategy: AggregateStrategyDef::CollectAll,
                max_buckets: None,
                max_bucket_size: None,
                bucket_ttl_ms: None,
                force_completion_on_stop: None,
                discard_on_timeout: None
            })),
            "aggregate"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::WireTap(WireTapStepDef {
                uri: "x".into()
            })),
            "wire_tap"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::DynamicRouter(DynamicRouterStepDef {
                expression: LanguageExpressionDef {
                    language: "simple".into(),
                    source: "x".into()
                },
                uri_delimiter: ",".into(),
                cache_size: 1000,
                ignore_invalid_endpoints: false,
                max_iterations: 100
            })),
            "dynamic_router"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::LoadBalance(LoadBalanceStepDef {
                strategy: LoadBalanceStrategyDef::RoundRobin,
                steps: vec![]
            })),
            "load_balance"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Multicast(MulticastStepDef {
                steps: vec![],
                parallel: false,
                parallel_limit: None,
                stop_on_exception: false,
                timeout_ms: None,
                aggregation: MulticastAggregationDef::LastWins
            })),
            "multicast"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::RoutingSlip(RoutingSlipStepDef {
                expression: LanguageExpressionDef {
                    language: "simple".into(),
                    source: "x".into()
                },
                uri_delimiter: ",".into(),
                cache_size: 1000,
                ignore_invalid_endpoints: false,
                max_hops: 1000
            })),
            "routing_slip"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::RecipientList(RecipientListStepDef {
                expression: LanguageExpressionDef {
                    language: "simple".into(),
                    source: "x".into()
                },
                delimiter: ",".into(),
                parallel: false,
                parallel_limit: None,
                stop_on_exception: false,
                aggregation: MulticastAggregationDef::LastWins
            })),
            "recipient_list"
        );
        assert_eq!(declarative_step_name(&DeclarativeStep::Stop), "stop");
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Throttle(ThrottleStepDef {
                max_requests: 10,
                period_ms: 1000,
                strategy: ThrottleStrategyDef::Delay,
                steps: vec![]
            })),
            "throttle"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Script(ScriptStepDef {
                expression: LanguageExpressionDef {
                    language: "rhai".into(),
                    source: "1".into()
                }
            })),
            "script"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::ConvertBodyTo(BodyTypeDef::Json)),
            "convert_body_to"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Bean(BeanStepDef::new("b", "m"))),
            "bean"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Delay(DelayStepDef {
                delay_ms: 100,
                dynamic_header: None
            })),
            "delay"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Loop(LoopStepDef {
                count: Some(3),
                while_predicate: None,
                steps: vec![],
                max_iterations: None,
            })),
            "loop"
        );
        assert_eq!(
            declarative_step_name(&DeclarativeStep::Function(FunctionStepDef {
                runtime: "deno".into(),
                source: "return {};".into(),
                timeout_ms: None,
            })),
            "function"
        );
    }

    #[test]
    fn compile_function_step_default_timeout() {
        let step = DeclarativeStep::Function(FunctionStepDef {
            runtime: "deno".into(),
            source: "return {};".into(),
            timeout_ms: None,
        });
        let compiled = compile_declarative_step(step).unwrap();
        match compiled {
            BuilderStep::DeclarativeFunction { definition } => {
                assert_eq!(definition.timeout_ms, 5000);
                assert_eq!(definition.runtime, "deno");
            }
            other => panic!("expected DeclarativeFunction, got {other:?}"),
        }
    }

    #[test]
    fn compile_circuit_breaker_def() {
        let def = DeclarativeCircuitBreaker {
            failure_threshold: 3,
            open_duration_ms: 5000,
            fallback: vec![],
        };
        let config = compile_circuit_breaker(def);
        assert_eq!(config.failure_threshold, 3);
        assert_eq!(config.open_duration, Duration::from_millis(5000));
    }

    #[test]
    fn ensure_known_exception_kind_valid() {
        assert!(ensure_known_exception_kind("Io").is_ok());
        assert!(ensure_known_exception_kind("ProcessorError").is_ok());
        assert!(ensure_known_exception_kind("ConsumerStopping").is_ok());
    }

    #[test]
    fn ensure_known_exception_kind_invalid() {
        assert!(ensure_known_exception_kind("NoSuchError").is_err());
        // TemplateReload is excluded by audit (rc-u5wt1): control-plane-only
        // raise sites, so it stays rejected with a Config error.
        assert!(matches!(
            ensure_known_exception_kind("TemplateReload"),
            Err(CamelError::Config(_))
        ));
    }

    #[test]
    fn exception_kind_matches_consumer_stopping() {
        assert!(exception_kind_matches(
            "ConsumerStopping",
            &CamelError::ConsumerStopping
        ));
        assert!(!exception_kind_matches(
            "ConsumerStopping",
            &CamelError::ProcessorError("x".into())
        ));
    }

    /// Minimal error-source double for constructing
    /// `CamelError::EndpointCreationFailedWithSource` in tests.
    #[derive(Debug)]
    struct DslTestSource;

    impl std::fmt::Display for DslTestSource {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "dsl test source")
        }
    }

    impl std::error::Error for DslTestSource {}

    #[test]
    fn endpoint_creation_failed_kind_matches_both_variants() {
        // sedamatch-4: the "EndpointCreationFailed" kind value denotes the
        // endpoint-creation failure family — it must match both the plain
        // variant and the source-carrying one.
        let plain = CamelError::EndpointCreationFailed("d".into());
        let with_src = CamelError::EndpointCreationFailedWithSource(
            "d".into(),
            camel_api::OpaqueErrorSource::new(std::sync::Arc::new(DslTestSource)),
        );
        assert!(exception_kind_matches("EndpointCreationFailed", &plain));
        assert!(exception_kind_matches("EndpointCreationFailed", &with_src));
    }

    #[test]
    fn wildcard_kind_passes_validation() {
        assert!(ensure_known_exception_kind("*").is_ok());
    }

    #[test]
    fn wildcard_kind_matches_every_variant() {
        assert!(exception_kind_matches(
            "*",
            &CamelError::ValidationError("x".into())
        ));
        assert!(exception_kind_matches(
            "*",
            &CamelError::ProcessorError("x".into())
        ));
        assert!(exception_kind_matches("*", &CamelError::Io("x".into())));
        assert!(exception_kind_matches(
            "*",
            &CamelError::CircuitOpen("x".into())
        ));
    }

    #[test]
    fn unknown_kind_still_rejected() {
        let err = ensure_known_exception_kind("NoSuchKind").unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("unknown exception kind"),
            "reject message must carry 'unknown exception kind': {msg}"
        );
    }

    #[test]
    fn wildcard_narrowed_by_message_falls_through() {
        let config = compile_error_handler(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![
                DeclarativeOnException {
                    kind: Some("*".into()),
                    message_contains: Some("timeout".into()),
                    status_range: None,
                    code: None,
                    retry: None,
                    steps: vec![],
                    handled: None,
                    continued: None,
                    handled_by: None,
                },
                DeclarativeOnException {
                    kind: Some("*".into()),
                    message_contains: None,
                    status_range: None,
                    code: None,
                    retry: None,
                    steps: vec![],
                    handled: None,
                    continued: None,
                    handled_by: None,
                },
            ]),
            use_original_message: false,
        })
        .expect("compile should succeed");

        assert_eq!(config.policies.len(), 2);
        assert!((config.policies[0].matches)(&CamelError::Io(
            "connection timeout".into()
        )));
        assert!(!(config.policies[0].matches)(&CamelError::Io(
            "disk full".into()
        )));
        assert!((config.policies[1].matches)(&CamelError::Io(
            "disk full".into()
        )));
    }

    #[test]
    fn wildcard_policy_matcher_is_catch_all_and_conjuncts_message() {
        let def = |message_contains: Option<String>| DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: None,
            on_exceptions: Some(vec![DeclarativeOnException {
                code: None,
                kind: Some("*".into()),
                message_contains,
                status_range: None,
                retry: None,
                steps: vec![],
                handled: None,
                continued: None,
                handled_by: None,
            }]),
            use_original_message: false,
        };

        let narrowed =
            compile_error_handler(def(Some("timeout".into()))).expect("compile should succeed");
        assert_eq!(narrowed.policies.len(), 1);
        assert!((narrowed.policies[0].matches)(&CamelError::Io(
            "connection timeout".into()
        )));
        assert!(!(narrowed.policies[0].matches)(&CamelError::Io(
            "disk full".into()
        )));

        let catch_all = compile_error_handler(def(None)).expect("compile should succeed");
        assert_eq!(catch_all.policies.len(), 1);
        assert!((catch_all.policies[0].matches)(
            &CamelError::ValidationError("anything".into())
        ));
    }

    #[test]
    fn compile_aggregate_step_timeout_and_size() {
        let def = AggregateStepDef {
            header: "corr".into(),
            correlation_key: None,
            completion_size: Some(5),
            completion_timeout_ms: Some(2000),
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        };
        let result = compile_aggregate_step(def);
        assert!(result.is_ok());
    }

    #[test]
    fn compile_aggregate_step_timeout_only() {
        let def = AggregateStepDef {
            header: "corr".into(),
            correlation_key: None,
            completion_size: None,
            completion_timeout_ms: Some(1000),
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        };
        let result = compile_aggregate_step(def);
        assert!(result.is_ok());
    }

    #[test]
    fn compile_aggregate_step_accepts_predicate() {
        let def = AggregateStepDef {
            header: "corr".into(),
            correlation_key: None,
            completion_size: None,
            completion_timeout_ms: None,
            completion_predicate: Some(make_predicate("true")),
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        };
        let result = compile_aggregate_step_to_canonical(def);
        assert!(
            result.is_ok(),
            "canonical path must accept predicate: {:?}",
            result.err()
        );
        if let Ok(CanonicalStepSpec::Aggregate(spec)) = result {
            assert!(
                spec.completion_predicate.is_some(),
                "canonical spec must carry the predicate"
            );
        } else {
            panic!("expected Aggregate canonical step");
        }
    }

    #[test]
    fn compile_aggregate_step_builder_path_rejects_predicate() {
        let def = AggregateStepDef {
            header: "corr".into(),
            correlation_key: None,
            completion_size: None,
            completion_timeout_ms: None,
            completion_predicate: Some(make_predicate("true")),
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        };
        let result = compile_aggregate_step(def);
        assert!(result.is_err(), "builder path must reject predicate");
        let msg = format!("{}", result.unwrap_err());
        assert!(
            msg.contains("canonical route path"),
            "reject message must name the canonical path: {}",
            msg
        );
    }

    #[test]
    fn compile_aggregate_step_with_extras() {
        let def = AggregateStepDef {
            header: "corr".into(),
            correlation_key: None,
            completion_size: Some(3),
            completion_timeout_ms: None,
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: Some(100),
            max_bucket_size: Some(100),
            bucket_ttl_ms: Some(60000),
            force_completion_on_stop: Some(true),
            discard_on_timeout: Some(true),
        };
        let result = compile_aggregate_step(def);
        assert!(result.is_ok());
    }

    #[test]
    fn compile_canonical_aggregate_predicate_only_is_single_predicate_expr() {
        // predicate alone, no size, no timeout → Single(PredicateExpr), NOT Size(1)+predicate.
        let spec = CanonicalAggregateSpec {
            header: "corr".into(),
            completion_size: None,
            completion_timeout_ms: None,
            correlation_key: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
            strategy: CanonicalAggregateStrategySpec::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            completion_predicate: Some(LanguageExpressionDef {
                language: "simple".into(),
                source: "${body} == 'DONE'".into(),
            }),
        };
        let step = compile_canonical_aggregate(spec).expect("must compile");
        match step {
            BuilderStep::Aggregate { config } => {
                use camel_api::aggregator::{CompletionCondition, CompletionMode};
                match &config.completion {
                    CompletionMode::Single(CompletionCondition::PredicateExpr { .. }) => {}
                    other => panic!("expected Single(PredicateExpr), got {:?}", other),
                }
            }
            _ => panic!("expected BuilderStep::Aggregate"),
        }
    }

    #[test]
    fn compile_canonical_aggregate_size_timeout_predicate_is_any_of_three() {
        let spec = CanonicalAggregateSpec {
            header: "corr".into(),
            completion_size: Some(3),
            completion_timeout_ms: Some(5000),
            correlation_key: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
            strategy: CanonicalAggregateStrategySpec::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            completion_predicate: Some(LanguageExpressionDef {
                language: "simple".into(),
                source: "${body} == 'DONE'".into(),
            }),
        };
        let step = compile_canonical_aggregate(spec).expect("must compile");
        match step {
            BuilderStep::Aggregate { config } => {
                use camel_api::aggregator::{CompletionCondition, CompletionMode};
                match &config.completion {
                    CompletionMode::Any(conds) => {
                        assert_eq!(conds.len(), 3, "size + timeout + predicate = 3 conditions");
                        assert!(
                            conds
                                .iter()
                                .any(|c| matches!(c, CompletionCondition::Size(_)))
                        );
                        assert!(
                            conds
                                .iter()
                                .any(|c| matches!(c, CompletionCondition::Timeout(_)))
                        );
                        assert!(
                            conds
                                .iter()
                                .any(|c| matches!(c, CompletionCondition::PredicateExpr { .. }))
                        );
                    }
                    other => panic!("expected Any with 3 conditions, got {:?}", other),
                }
            }
            _ => panic!("expected BuilderStep::Aggregate"),
        }
    }

    fn assert_correlation_parity(
        label: &str,
        builder: &CorrelationStrategy,
        canonical: &CorrelationStrategy,
    ) {
        match (builder, canonical) {
            (CorrelationStrategy::HeaderName(b), CorrelationStrategy::HeaderName(c)) => {
                assert_eq!(b, c, "{label}: header names must be equal");
            }
            (
                CorrelationStrategy::Expression {
                    expr: b_expr,
                    language: b_language,
                },
                CorrelationStrategy::Expression {
                    expr: c_expr,
                    language: c_language,
                },
            ) => {
                assert_eq!(b_expr, c_expr, "{label}: expressions must be equal");
                assert_eq!(b_language, c_language, "{label}: languages must be equal");
            }
            (CorrelationStrategy::Fn(_), CorrelationStrategy::Fn(_)) => {}
            _ => panic!("{label}: correlation variant mismatch: {builder:?} vs {canonical:?}"),
        }
    }

    #[test]
    fn canonical_path_lowers_correlation_key_expression() {
        let def = AggregateStepDef {
            header: "region".to_string(),
            correlation_key: Some("${header.orderId}".to_string()),
            completion_size: Some(2),
            completion_timeout_ms: None,
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        };
        let canonical = compile_aggregate_step_to_canonical(def).expect("must lower to canonical");
        let CanonicalStepSpec::Aggregate(spec) = canonical else {
            panic!("expected Aggregate canonical step");
        };
        let step = compile_canonical_aggregate(spec).expect("must compile");
        let BuilderStep::Aggregate { config } = step else {
            panic!("expected Aggregate step");
        };
        assert!(
            matches!(
                config.correlation,
                CorrelationStrategy::Expression { ref expr, ref language }
                    if expr == "${header.orderId}" && language == "simple"
            ),
            "expected Expression correlation, got: {:?}",
            config.correlation
        );
    }

    #[test]
    fn canonical_path_expression_only_empty_header_lowers_expression() {
        let def = AggregateStepDef {
            header: String::new(),
            correlation_key: Some("${body.id}".to_string()),
            completion_size: None,
            completion_timeout_ms: None,
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        };
        let canonical = compile_aggregate_step_to_canonical(def).expect("must lower to canonical");
        let CanonicalStepSpec::Aggregate(spec) = canonical else {
            panic!("expected Aggregate canonical step");
        };
        let step = compile_canonical_aggregate(spec).expect("must compile");
        let BuilderStep::Aggregate { config } = step else {
            panic!("expected Aggregate step");
        };
        assert!(
            matches!(
                config.correlation,
                CorrelationStrategy::Expression { ref expr, ref language }
                    if expr == "${body.id}" && language == "simple"
            ),
            "expected Expression correlation, got: {:?}",
            config.correlation
        );
    }

    #[test]
    fn canonical_and_builder_paths_agree_on_correlation() {
        let cases: [(&str, Option<&str>); 3] = [
            ("orderId", None),
            ("", Some("${body.id}")),
            ("region", Some("${header.orderId}")),
        ];
        for (header, key) in cases {
            let def = AggregateStepDef {
                header: header.to_string(),
                correlation_key: key.map(str::to_string),
                completion_size: None,
                completion_timeout_ms: None,
                completion_predicate: None,
                strategy: AggregateStrategyDef::CollectAll,
                max_buckets: None,
                max_bucket_size: None,
                bucket_ttl_ms: None,
                force_completion_on_stop: None,
                discard_on_timeout: None,
            };
            let builder_step =
                compile_aggregate_step(def.clone()).expect("builder path must compile");
            let BuilderStep::Aggregate {
                config: builder_config,
            } = builder_step
            else {
                panic!("expected Aggregate step on builder path");
            };
            let canonical =
                compile_aggregate_step_to_canonical(def).expect("must lower to canonical");
            let CanonicalStepSpec::Aggregate(spec) = canonical else {
                panic!("expected Aggregate canonical step");
            };
            let canonical_step =
                compile_canonical_aggregate(spec).expect("canonical path must compile");
            let BuilderStep::Aggregate {
                config: canonical_config,
            } = canonical_step
            else {
                panic!("expected Aggregate step on canonical path");
            };
            assert_correlation_parity(
                header,
                &builder_config.correlation,
                &canonical_config.correlation,
            );
        }
    }

    #[test]
    fn canonical_recompile_of_canonicalized_expression_config_yields_expression() {
        // Shape emitted by canonicalize_aggregate for an Expression config:
        // the header carries the expression text and correlation_key repeats it.
        let spec = CanonicalAggregateSpec {
            header: "${header.orderId}".to_string(),
            completion_size: None,
            completion_timeout_ms: None,
            correlation_key: Some("${header.orderId}".to_string()),
            force_completion_on_stop: None,
            discard_on_timeout: None,
            strategy: CanonicalAggregateStrategySpec::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            completion_predicate: None,
        };
        let step = compile_canonical_aggregate(spec).expect("must compile");
        let BuilderStep::Aggregate { config } = step else {
            panic!("expected Aggregate step");
        };
        assert!(
            matches!(
                config.correlation,
                CorrelationStrategy::Expression { ref expr, ref language }
                    if expr == "${header.orderId}" && language == "simple"
            ),
            "expected Expression correlation, got: {:?}",
            config.correlation
        );
    }

    #[test]
    fn compile_step_to() {
        let step = DeclarativeStep::To(ToStepDef::new("direct:a"));
        let result = compile_declarative_step(step);
        assert!(matches!(result.unwrap(), BuilderStep::To(u) if u == "direct:a"));
    }

    #[test]
    fn compile_step_wire_tap() {
        let step = DeclarativeStep::WireTap(WireTapStepDef {
            uri: "log:tap".into(),
        });
        let result = compile_declarative_step(step);
        assert!(matches!(result.unwrap(), BuilderStep::WireTap { uri } if uri == "log:tap"));
    }

    #[test]
    fn compile_step_stop() {
        let step = DeclarativeStep::Stop;
        let result = compile_declarative_step(step);
        assert!(result.is_ok());
    }

    #[test]
    fn compile_step_bean() {
        let step = DeclarativeStep::Bean(BeanStepDef::new("myBean", "process"));
        let result = compile_declarative_step(step);
        match result.unwrap() {
            BuilderStep::Bean { name, method } => {
                assert_eq!(name, "myBean");
                assert_eq!(method, "process");
            }
            other => panic!("expected Bean, got {other:?}"),
        }
    }

    #[test]
    fn compile_step_delay() {
        let step = DeclarativeStep::Delay(DelayStepDef {
            delay_ms: 500,
            dynamic_header: None,
        });
        let result = compile_declarative_step(step);
        assert!(matches!(result.unwrap(), BuilderStep::Delay { .. }));
    }

    #[test]
    fn compile_step_delay_with_header() {
        let step = DeclarativeStep::Delay(DelayStepDef {
            delay_ms: 200,
            dynamic_header: Some("X-D".into()),
        });
        let result = compile_declarative_step(step);
        assert!(result.is_ok());
    }

    #[test]
    fn compile_step_dynamic_router() {
        let step = DeclarativeStep::DynamicRouter(DynamicRouterStepDef {
            expression: make_predicate("x"),
            uri_delimiter: ",".into(),
            cache_size: 500,
            ignore_invalid_endpoints: true,
            max_iterations: 100,
        });
        let result = compile_declarative_step(step);
        assert!(matches!(
            result.unwrap(),
            BuilderStep::DeclarativeDynamicRouter { .. }
        ));
    }

    #[test]
    fn compile_step_routing_slip() {
        let step = DeclarativeStep::RoutingSlip(RoutingSlipStepDef {
            expression: make_predicate("x"),
            uri_delimiter: ",".into(),
            cache_size: 500,
            ignore_invalid_endpoints: false,
            max_hops: 1000,
        });
        let result = compile_declarative_step(step);
        assert!(matches!(
            result.unwrap(),
            BuilderStep::DeclarativeRoutingSlip { .. }
        ));
    }

    #[test]
    fn routing_slip_yaml_max_hops_defaults_and_overrides() {
        let overridden = crate::yaml::parse_yaml(
            r#"
routes:
  - id: routing-slip-max-hops-override
    from: "direct:in"
    steps:
      - routing_slip:
          simple: "${body}"
          max_hops: 4
"#,
        )
        .expect("routing slip override YAML must parse and compile");
        let defaulted = crate::yaml::parse_yaml(
            r#"
routes:
  - id: routing-slip-max-hops-default
    from: "direct:in"
    steps:
      - routing_slip:
          simple: "${body}"
"#,
        )
        .expect("routing slip default YAML must parse and compile");

        let BuilderStep::DeclarativeRoutingSlip { max_hops, .. } = &overridden[0].steps()[0] else {
            panic!(
                "expected DeclarativeRoutingSlip, got {:?}",
                overridden[0].steps()[0]
            );
        };
        assert_eq!(*max_hops, 4, "explicit max_hops must reach the step");

        let BuilderStep::DeclarativeRoutingSlip { max_hops, .. } = &defaulted[0].steps()[0] else {
            panic!(
                "expected DeclarativeRoutingSlip, got {:?}",
                defaulted[0].steps()[0]
            );
        };
        assert_eq!(
            *max_hops,
            camel_api::routing_slip::DEFAULT_MAX_HOPS,
            "absent max_hops must default to DEFAULT_MAX_HOPS"
        );
        assert_eq!(*max_hops, 1000);
    }

    async fn routing_slip_mock_arrivals(
        mock: &camel_component_mock::MockComponent,
    ) -> Vec<(u64, String)> {
        let mut arrivals = Vec::new();
        for name in ["a", "b", "c", "d", "e"] {
            if let Some(endpoint) = mock.get_endpoint(name) {
                for index in endpoint.get_arrival_indices().await {
                    arrivals.push((index, name.to_string()));
                }
            }
        }
        arrivals.sort_by_key(|(index, _)| *index);
        arrivals
    }

    fn routing_slip_exchange(slip: &str) -> camel_api::Exchange {
        let mut message = camel_api::Message::new("routing slip payload");
        message.set_header("slip", camel_api::Value::String(slip.to_string()));
        camel_api::Exchange::new(message)
    }

    #[tokio::test]
    async fn routing_slip_yaml_route_max_hops_reaches_processor() {
        use tower::ServiceExt;

        let mut ctx = camel_core::CamelContext::builder()
            .build()
            .await
            .expect("build context");
        let mock = camel_component_mock::MockComponent::new();
        ctx.register_component(mock.clone());
        ctx.register_component(camel_component_direct::DirectComponent::new());

        let definitions = crate::yaml::parse_yaml(
            r#"
routes:
  - id: routing-slip-max-hops-cap
    from: "direct:in"
    steps:
      - routing_slip:
          simple: "${header.slip}"
          max_hops: 4
"#,
        )
        .expect("routing slip YAML must parse and compile");
        for definition in definitions {
            ctx.add_route_definition(definition)
                .await
                .expect("route definition must add");
        }
        ctx.start().await.expect("context must start");

        let component = ctx
            .registry()
            .get("direct")
            .expect("direct component registered");
        let producer_ctx = ctx.producer_context();
        let endpoint = component
            .create_endpoint("direct:in", &ctx)
            .expect("direct endpoint must resolve");
        let producer = endpoint
            .create_producer(
                Arc::new(camel_component_api::NoOpComponentContext),
                &producer_ctx,
            )
            .expect("direct producer must build");

        let result = producer
            .clone()
            .oneshot(routing_slip_exchange("mock:a,mock:b,mock:c,mock:d,mock:e"))
            .await;
        let err = result.expect_err("five-hop slip must be rejected by cap 4");
        let msg = match &err {
            CamelError::ProcessorError(msg) => msg.clone(),
            other => panic!("expected ProcessorError, got {other:?}"),
        };
        assert!(
            msg.contains("Routing slip"),
            "error must name the routing slip: {msg}"
        );
        assert!(msg.contains("4"), "error must name cap 4: {msg}");
        assert!(msg.contains("5"), "error must name count 5: {msg}");
        assert!(
            !msg.contains("mock:"),
            "error must not leak any slip URI: {msg}"
        );
        assert!(
            routing_slip_mock_arrivals(&mock).await.is_empty(),
            "rejected slip must not dispatch to any mock endpoint"
        );

        let result = producer
            .oneshot(routing_slip_exchange("mock:a,mock:b,mock:c,mock:d"))
            .await;
        result.expect("four-hop slip must succeed under cap 4");

        let arrivals = routing_slip_mock_arrivals(&mock).await;
        let names: Vec<String> = arrivals.into_iter().map(|(_, name)| name).collect();
        assert_eq!(
            names,
            vec!["a", "b", "c", "d"],
            "at-cap slip must dispatch in order to a, b, c, d and never e"
        );

        ctx.stop().await.expect("context must stop");
    }

    #[test]
    fn compile_step_recipient_list() {
        let step = DeclarativeStep::RecipientList(RecipientListStepDef {
            expression: make_predicate("x"),
            delimiter: ",".into(),
            parallel: true,
            parallel_limit: Some(4),
            stop_on_exception: false,
            aggregation: MulticastAggregationDef::CollectAll,
        });
        let result = compile_declarative_step(step);
        assert!(matches!(
            result.unwrap(),
            BuilderStep::DeclarativeRecipientList { .. }
        ));
    }

    #[test]
    fn compile_step_script() {
        let step = DeclarativeStep::Script(ScriptStepDef {
            expression: make_predicate("1+1"),
        });
        let result = compile_declarative_step(step);
        assert!(matches!(
            result.unwrap(),
            BuilderStep::DeclarativeScript { .. }
        ));
    }

    #[test]
    fn compile_step_throttle() {
        let step = DeclarativeStep::Throttle(ThrottleStepDef {
            max_requests: 10,
            period_ms: 1000,
            strategy: ThrottleStrategyDef::Reject,
            steps: vec![],
        });
        let result = compile_declarative_step(step);
        assert!(matches!(result.unwrap(), BuilderStep::Throttle { .. }));
    }

    #[test]
    fn compile_step_load_balance_round_robin() {
        let step = DeclarativeStep::LoadBalance(LoadBalanceStepDef {
            strategy: LoadBalanceStrategyDef::RoundRobin,
            steps: vec![DeclarativeStep::To(ToStepDef::new("direct:a"))],
        });
        let result = compile_declarative_step(step);
        assert!(matches!(result.unwrap(), BuilderStep::LoadBalance { .. }));
    }

    #[test]
    fn compile_step_load_balance_weighted() {
        let step = DeclarativeStep::LoadBalance(LoadBalanceStepDef {
            strategy: LoadBalanceStrategyDef::Weighted {
                distribution_ratio: "3,1".into(),
            },
            steps: vec![
                DeclarativeStep::To(ToStepDef::new("direct:a")),
                DeclarativeStep::To(ToStepDef::new("direct:b")),
            ],
        });
        let result = compile_declarative_step(step);
        assert!(result.is_ok());
    }

    #[test]
    fn compile_step_load_balance_weighted_bad_ratio() {
        let step = DeclarativeStep::LoadBalance(LoadBalanceStepDef {
            strategy: LoadBalanceStrategyDef::Weighted {
                distribution_ratio: "abc".into(),
            },
            steps: vec![DeclarativeStep::To(ToStepDef::new("direct:a"))],
        });
        assert!(compile_declarative_step(step).is_err());
    }

    #[test]
    fn compile_step_load_balance_weighted_mismatched_count() {
        let step = DeclarativeStep::LoadBalance(LoadBalanceStepDef {
            strategy: LoadBalanceStrategyDef::Weighted {
                distribution_ratio: "3,1".into(),
            },
            steps: vec![DeclarativeStep::To(ToStepDef::new("direct:a"))],
        });
        assert!(compile_declarative_step(step).is_err());
    }

    #[test]
    fn compile_step_convert_body_to_text() {
        let step = DeclarativeStep::ConvertBodyTo(BodyTypeDef::Text);
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_convert_body_to_json() {
        let step = DeclarativeStep::ConvertBodyTo(BodyTypeDef::Json);
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_convert_body_to_bytes() {
        let step = DeclarativeStep::ConvertBodyTo(BodyTypeDef::Bytes);
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_convert_body_to_xml() {
        let step = DeclarativeStep::ConvertBodyTo(BodyTypeDef::Xml);
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_convert_body_to_empty() {
        let step = DeclarativeStep::ConvertBodyTo(BodyTypeDef::Empty);
        assert!(compile_declarative_step(step).is_ok());
    }

    fn make_when(simple_src: &str) -> WhenStepDef {
        WhenStepDef {
            predicate: make_predicate(simple_src),
            steps: vec![],
        }
    }

    #[test]
    fn compile_step_choice_with_otherwise() {
        let step = DeclarativeStep::Choice(ChoiceStepDef {
            whens: vec![make_when("true")],
            otherwise: Some(vec![DeclarativeStep::Stop]),
        });
        let result = compile_declarative_step(step);
        assert!(matches!(
            result.unwrap(),
            BuilderStep::DeclarativeChoice { .. }
        ));
    }

    #[test]
    fn compile_step_choice_without_otherwise() {
        let step = DeclarativeStep::Choice(ChoiceStepDef {
            whens: vec![],
            otherwise: None,
        });
        let result = compile_declarative_step(step);
        assert!(matches!(
            result.unwrap(),
            BuilderStep::DeclarativeChoice { .. }
        ));
    }

    #[test]
    fn compile_step_filter() {
        let step = DeclarativeStep::Filter(FilterStepDef {
            predicate: make_predicate("true"),
            steps: vec![DeclarativeStep::Stop],
        });
        let result = compile_declarative_step(step);
        assert!(matches!(
            result.unwrap(),
            BuilderStep::DeclarativeFilter { .. }
        ));
    }

    #[test]
    fn compile_step_multicast() {
        let step = DeclarativeStep::Multicast(MulticastStepDef {
            steps: vec![DeclarativeStep::To(ToStepDef::new("direct:a"))],
            parallel: true,
            parallel_limit: Some(2),
            stop_on_exception: false,
            timeout_ms: Some(5000),
            aggregation: MulticastAggregationDef::CollectAll,
        });
        let result = compile_declarative_step(step);
        assert!(matches!(result.unwrap(), BuilderStep::Multicast { .. }));
    }

    #[test]
    fn compile_step_split_body_lines() {
        let step = DeclarativeStep::Split(SplitStepDef {
            expression: SplitExpressionDef::BodyLines,
            aggregation: SplitAggregationDef::LastWins,
            parallel: false,
            parallel_limit: None,
            trace_item_threshold: None,
            stop_on_exception: false,
            steps: vec![],
        });
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_split_body_json_array() {
        let step = DeclarativeStep::Split(SplitStepDef {
            expression: SplitExpressionDef::BodyJsonArray,
            aggregation: SplitAggregationDef::CollectAll,
            parallel: true,
            parallel_limit: Some(4),
            trace_item_threshold: None,
            stop_on_exception: true,
            steps: vec![],
        });
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_split_language() {
        let step = DeclarativeStep::Split(SplitStepDef {
            expression: SplitExpressionDef::Language(make_predicate("x")),
            aggregation: SplitAggregationDef::Original,
            parallel: false,
            parallel_limit: None,
            trace_item_threshold: None,
            stop_on_exception: false,
            steps: vec![],
        });
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_log_expression() {
        let step = DeclarativeStep::Log(LogStepDef {
            message: ValueSourceDef::Expression(make_predicate("${body}")),
            level: LogLevelDef::Info,
        });
        let result = compile_declarative_step(step);
        assert!(matches!(
            result.unwrap(),
            BuilderStep::DeclarativeLog { .. }
        ));
    }

    #[test]
    fn compile_step_set_header() {
        let step = DeclarativeStep::SetHeader(SetHeaderStepDef {
            key: "myKey".into(),
            value: ValueSourceDef::Literal(serde_json::json!("myValue")),
        });
        let result = compile_declarative_step(step);
        assert!(matches!(
            result.unwrap(),
            BuilderStep::DeclarativeSetHeader { .. }
        ));
    }

    #[test]
    fn compile_step_set_body() {
        let step = DeclarativeStep::SetBody(SetBodyStepDef {
            value: ValueSourceDef::Literal(serde_json::json!("hello")),
        });
        let result = compile_declarative_step(step);
        assert!(matches!(
            result.unwrap(),
            BuilderStep::DeclarativeSetBody { .. }
        ));
    }

    #[test]
    fn compile_declarative_route_minimal() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "direct:start".into(),
            route_id: "test-route".into(),
            auto_startup: true,
            startup_order: 1000,
            concurrency: None,
            error_handler: None,
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: None,
            steps: vec![DeclarativeStep::Stop],
            trace_attributes: None,
        };
        let result = compile_declarative_route(route);
        assert!(result.is_ok());
    }

    #[test]
    fn compile_declarative_route_with_error_handler() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "direct:start".into(),
            route_id: "test-route".into(),
            auto_startup: true,
            startup_order: 1000,
            concurrency: None,
            error_handler: Some(DeclarativeErrorHandler {
                dead_letter_channel: Some("log:dlq".into()),
                retry: None,
                on_exceptions: None,
                use_original_message: false,
            }),
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: None,
            steps: vec![],
            trace_attributes: None,
        };
        let result = compile_declarative_route(route);
        assert!(result.is_ok());
    }

    #[test]
    fn compile_declarative_route_with_circuit_breaker() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "direct:start".into(),
            route_id: "test-route".into(),
            auto_startup: false,
            startup_order: 500,
            concurrency: Some(DeclarativeConcurrency::Concurrent { max: Some(4) }),
            error_handler: None,
            circuit_breaker: Some(DeclarativeCircuitBreaker {
                failure_threshold: 3,
                open_duration_ms: 5000,
                fallback: vec![],
            }),
            security_policy: None,
            unit_of_work: None,
            steps: vec![DeclarativeStep::To(ToStepDef::new("log:out"))],
            trace_attributes: None,
        };
        let result = compile_declarative_route(route);
        assert!(result.is_ok());
    }

    #[test]
    fn compile_step_load_balance_failover() {
        let step = DeclarativeStep::LoadBalance(LoadBalanceStepDef {
            strategy: LoadBalanceStrategyDef::Failover,
            steps: vec![DeclarativeStep::To(ToStepDef::new("direct:a"))],
        });
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_load_balance_random() {
        let step = DeclarativeStep::LoadBalance(LoadBalanceStepDef {
            strategy: LoadBalanceStrategyDef::Random,
            steps: vec![DeclarativeStep::To(ToStepDef::new("direct:a"))],
        });
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_throttle_drop() {
        let step = DeclarativeStep::Throttle(ThrottleStepDef {
            max_requests: 5,
            period_ms: 500,
            strategy: ThrottleStrategyDef::Drop,
            steps: vec![DeclarativeStep::To(ToStepDef::new("direct:a"))],
        });
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_throttle_delay() {
        let step = DeclarativeStep::Throttle(ThrottleStepDef {
            max_requests: 100,
            period_ms: 2000,
            strategy: ThrottleStrategyDef::Delay,
            steps: vec![],
        });
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_log_literal_number() {
        let step = DeclarativeStep::Log(LogStepDef {
            message: ValueSourceDef::Literal(serde_json::json!(42)),
            level: LogLevelDef::Debug,
        });
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_step_log_literal_string() {
        let step = DeclarativeStep::Log(LogStepDef {
            message: ValueSourceDef::Literal(serde_json::Value::String("hello".into())),
            level: LogLevelDef::Warn,
        });
        assert!(compile_declarative_step(step).is_ok());
    }

    #[test]
    fn compile_canonical_step_covers_all_variants() {
        use camel_api::LanguageExpressionDef;
        use camel_api::runtime::{
            CanonicalAggregateSpec, CanonicalAggregateStrategySpec, CanonicalSplitAggregationSpec,
            CanonicalSplitExpressionSpec, CanonicalStepSpec, CanonicalWhenSpec,
        };

        let threshold = camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD;

        let step = compile_canonical_step(
            CanonicalStepSpec::To {
                uri: "log:out".into(),
            },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::To(_)));

        let step = compile_canonical_step(
            CanonicalStepSpec::Log {
                message: "hello".into(),
            },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::Log { .. }));

        let step = compile_canonical_step(
            CanonicalStepSpec::WireTap {
                uri: "direct:audit".into(),
            },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::WireTap { .. }));

        let step = compile_canonical_step(CanonicalStepSpec::Stop, threshold).unwrap();
        assert!(matches!(step, BuilderStep::Stop));

        let step = compile_canonical_step(
            CanonicalStepSpec::Script {
                expression: LanguageExpressionDef {
                    language: "simple".into(),
                    source: "${body}".into(),
                },
            },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::DeclarativeScript { .. }));

        let step = compile_canonical_step(
            CanonicalStepSpec::Delay {
                delay_ms: 500,
                dynamic_header: None,
            },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::Delay { .. }));

        let step = compile_canonical_step(
            CanonicalStepSpec::Filter {
                predicate: LanguageExpressionDef {
                    language: "simple".into(),
                    source: "${body} != null".into(),
                },
                steps: vec![CanonicalStepSpec::Stop],
            },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::DeclarativeFilter { .. }));

        let step = compile_canonical_step(
            CanonicalStepSpec::Choice {
                whens: vec![CanonicalWhenSpec {
                    predicate: LanguageExpressionDef {
                        language: "simple".into(),
                        source: "${body} == 1".into(),
                    },
                    steps: vec![CanonicalStepSpec::To {
                        uri: "mock:a".into(),
                    }],
                }],
                otherwise: Some(vec![CanonicalStepSpec::To {
                    uri: "mock:b".into(),
                }]),
            },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::DeclarativeChoice { .. }));

        let step = compile_canonical_step(
            CanonicalStepSpec::Split {
                expression: CanonicalSplitExpressionSpec::BodyLines,
                aggregation: CanonicalSplitAggregationSpec::CollectAll,
                parallel: false,
                parallel_limit: None,
                trace_item_threshold: None,
                stop_on_exception: false,
                steps: vec![CanonicalStepSpec::To {
                    uri: "log:line".into(),
                }],
            },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::Split { .. }));

        let step = compile_canonical_step(
            CanonicalStepSpec::Split {
                expression: CanonicalSplitExpressionSpec::Language(LanguageExpressionDef {
                    language: "simple".into(),
                    source: "${body.items}".into(),
                }),
                aggregation: CanonicalSplitAggregationSpec::Original,
                parallel: false,
                parallel_limit: None,
                trace_item_threshold: None,
                stop_on_exception: false,
                steps: vec![CanonicalStepSpec::Stop],
            },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::DeclarativeSplit { .. }));

        let step = compile_canonical_step(
            CanonicalStepSpec::Aggregate(CanonicalAggregateSpec {
                header: "corr-id".into(),
                completion_size: Some(5),
                completion_timeout_ms: Some(1000),
                correlation_key: Some("simple:${header.id}".into()),
                force_completion_on_stop: Some(true),
                discard_on_timeout: Some(false),
                strategy: CanonicalAggregateStrategySpec::CollectAll,
                max_buckets: Some(100),
                max_bucket_size: None,
                bucket_ttl_ms: Some(60000),
                completion_predicate: None,
            }),
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::Aggregate { .. }));

        let step = compile_canonical_step(
            CanonicalStepSpec::CacheClear { repository: None },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::CacheClear { .. }));

        let step = compile_canonical_step(
            CanonicalStepSpec::CacheStats {
                repository: Some("memory".into()),
            },
            threshold,
        )
        .unwrap();
        assert!(matches!(step, BuilderStep::CacheStats { .. }));
    }

    #[test]
    fn split_trace_item_threshold_default_is_100() {
        use camel_api::runtime::{
            CanonicalSplitAggregationSpec, CanonicalSplitExpressionSpec, CanonicalStepSpec,
        };

        let threshold = camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD;
        let step = compile_canonical_step(
            CanonicalStepSpec::Split {
                expression: CanonicalSplitExpressionSpec::BodyLines,
                aggregation: CanonicalSplitAggregationSpec::CollectAll,
                parallel: false,
                parallel_limit: None,
                trace_item_threshold: None,
                stop_on_exception: false,
                steps: vec![],
            },
            threshold,
        )
        .unwrap();
        match step {
            BuilderStep::Split { config, .. } => {
                assert_eq!(config.trace_item_threshold, 100);
            }
            _ => panic!("expected BuilderStep::Split"),
        }
    }

    #[test]
    fn split_trace_item_threshold_zero_is_threaded() {
        use camel_api::runtime::{
            CanonicalSplitAggregationSpec, CanonicalSplitExpressionSpec, CanonicalStepSpec,
        };

        let threshold = camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD;
        let step = compile_canonical_step(
            CanonicalStepSpec::Split {
                expression: CanonicalSplitExpressionSpec::BodyLines,
                aggregation: CanonicalSplitAggregationSpec::CollectAll,
                parallel: false,
                parallel_limit: None,
                trace_item_threshold: Some(0),
                stop_on_exception: false,
                steps: vec![],
            },
            threshold,
        )
        .unwrap();
        match step {
            BuilderStep::Split { config, .. } => {
                assert_eq!(config.trace_item_threshold, 0);
            }
            _ => panic!("expected BuilderStep::Split"),
        }
    }

    #[test]
    fn declarative_language_split_threads_trace_threshold() {
        use camel_api::runtime::{
            CanonicalSplitAggregationSpec, CanonicalSplitExpressionSpec, CanonicalStepSpec,
        };

        let threshold = camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD;
        let expression = LanguageExpressionDef {
            language: "simple".into(),
            source: "${body.items}".into(),
        };
        let step = compile_canonical_step(
            CanonicalStepSpec::Split {
                expression: CanonicalSplitExpressionSpec::Language(expression.clone()),
                aggregation: CanonicalSplitAggregationSpec::Original,
                parallel: false,
                parallel_limit: None,
                trace_item_threshold: Some(4),
                stop_on_exception: false,
                steps: vec![],
            },
            threshold,
        )
        .unwrap();
        match step {
            BuilderStep::DeclarativeSplit {
                trace_item_threshold,
                ..
            } => assert_eq!(trace_item_threshold, Some(4)),
            _ => panic!("expected BuilderStep::DeclarativeSplit"),
        }

        let step = compile_canonical_step(
            CanonicalStepSpec::Split {
                expression: CanonicalSplitExpressionSpec::Language(expression),
                aggregation: CanonicalSplitAggregationSpec::Original,
                parallel: false,
                parallel_limit: None,
                trace_item_threshold: None,
                stop_on_exception: false,
                steps: vec![],
            },
            threshold,
        )
        .unwrap();
        match step {
            BuilderStep::DeclarativeSplit {
                trace_item_threshold,
                ..
            } => assert_eq!(trace_item_threshold, None),
            _ => panic!("expected BuilderStep::DeclarativeSplit"),
        }
    }

    // --- DSL-level validation tests (DSL-001, DSL-002, DSL-004) ---

    fn make_basic_route(from: &str, steps: Vec<DeclarativeStep>) -> DeclarativeRoute {
        DeclarativeRoute {
            http_error_mapping: None,
            from: from.into(),
            route_id: "test-route".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: None,
            error_handler: None,
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: None,
            steps,
            trace_attributes: None,
        }
    }

    fn assert_config_error(result: Result<RouteDefinition, CamelError>, needle: &str) {
        let err = result.err().expect("expected Config error");
        assert!(
            matches!(err, CamelError::Config(ref s) if s.contains(needle)),
            "expected Config error containing '{needle}', got: {err:?}"
        );
    }

    /// A `metric` step whose counter declares one literal label.
    fn metric_step_with_counter(outcome: &str) -> DeclarativeStep {
        DeclarativeStep::Metric(camel_api::user_metrics::MetricStepSpec {
            inc: Some(camel_api::user_metrics::CounterSpec {
                name: "orders_total".into(),
                by: 1,
                labels: std::collections::BTreeMap::from([(
                    "outcome".to_string(),
                    camel_api::user_metrics::LabelExpr::Literal(outcome.to_string()),
                )]),
            }),
            record: None,
        })
    }

    #[test]
    fn metric_step_compiles_to_builder_step() {
        let route = make_basic_route("direct:start", vec![metric_step_with_counter("success")]);
        let compiled = compile_declarative_route(route).expect("metric step must compile");
        match &compiled.steps()[0] {
            BuilderStep::Metric { .. } => {}
            other => panic!("expected BuilderStep::Metric, got {other:?}"),
        }
    }

    #[test]
    fn metric_step_without_instrument_fails_compile() {
        let result = compile_declarative_step(DeclarativeStep::Metric(
            camel_api::user_metrics::MetricStepSpec {
                inc: None,
                record: None,
            },
        ));
        let err = result.expect_err("an empty metric step must not compile");
        assert!(
            matches!(
                &err,
                CamelError::UserMetric(camel_api::user_metrics::MetricStepError::InstrumentMissing)
            ),
            "expected CamelError::UserMetric(InstrumentMissing), got: {err:?}"
        );
        assert!(
            err.to_string().contains("metric"),
            "the load error must name the step, got: {err}"
        );
    }

    #[test]
    fn canonical_v2_rejects_metric_step() {
        let route = make_basic_route("direct:start", vec![metric_step_with_counter("success")]);
        let err = compile_declarative_route_to_canonical(route, false)
            .expect_err("canonical v2 must reject the metric step");
        assert!(
            err.to_string().contains("metric"),
            "the canonical rejection must name the step, got: {err}"
        );
    }

    #[test]
    fn test_empty_from_uri_rejected() {
        let route = make_basic_route("", vec![]);
        assert_config_error(compile_declarative_route(route), "'from'");
    }

    #[test]
    fn test_whitespace_from_uri_rejected() {
        let route = make_basic_route("   ", vec![]);
        assert_config_error(compile_declarative_route(route), "'from'");
    }

    #[test]
    fn test_empty_to_uri_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::To(ToStepDef::new(""))],
        );
        assert_config_error(compile_declarative_route(route), "'to'");
    }

    #[test]
    fn test_whitespace_to_uri_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::To(ToStepDef::new("  "))],
        );
        assert_config_error(compile_declarative_route(route), "'to'");
    }

    #[test]
    fn test_empty_wire_tap_uri_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::WireTap(WireTapStepDef {
                uri: "  ".into(),
            })],
        );
        assert_config_error(compile_declarative_route(route), "'wire_tap'");
    }

    #[test]
    fn test_empty_set_header_key_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::SetHeader(SetHeaderStepDef::literal(
                "", "value",
            ))],
        );
        assert_config_error(compile_declarative_route(route), "set_header");
    }

    #[test]
    fn test_whitespace_set_header_key_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::SetHeader(SetHeaderStepDef::literal(
                "  ", "value",
            ))],
        );
        assert_config_error(compile_declarative_route(route), "set_header");
    }

    #[test]
    fn test_empty_set_property_key_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::SetProperty(SetPropertyStepDef::literal(
                "", "value",
            ))],
        );
        assert_config_error(compile_declarative_route(route), "set_property");
    }

    #[test]
    fn test_zero_throttle_max_requests_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::Throttle(ThrottleStepDef {
                max_requests: 0,
                period_ms: 1000,
                strategy: ThrottleStrategyDef::Reject,
                steps: vec![],
            })],
        );
        assert_config_error(compile_declarative_route(route), "max_requests");
    }

    #[test]
    fn test_zero_throttle_period_ms_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::Throttle(ThrottleStepDef {
                max_requests: 10,
                period_ms: 0,
                strategy: ThrottleStrategyDef::Reject,
                steps: vec![],
            })],
        );
        assert_config_error(compile_declarative_route(route), "period_ms");
    }

    #[test]
    fn test_zero_delay_ms_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::Delay(DelayStepDef {
                delay_ms: 0,
                dynamic_header: None,
            })],
        );
        assert_config_error(compile_declarative_route(route), "delay_ms");
    }

    #[test]
    fn test_zero_loop_count_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::Loop(LoopStepDef {
                count: Some(0),
                while_predicate: None,
                steps: vec![],
                max_iterations: None,
            })],
        );
        assert_config_error(compile_declarative_route(route), "loop count");
    }

    #[test]
    fn test_loop_rejects_count_and_predicate_together() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::Loop(LoopStepDef {
                count: Some(2),
                while_predicate: Some(make_predicate("${header.go} == true")),
                steps: vec![],
                max_iterations: None,
            })],
        );
        assert_config_error(
            compile_declarative_route(route),
            "loop cannot have both count and predicate",
        );
    }

    #[test]
    fn aggregate_missing_both_sources_is_rejected() {
        let step = DeclarativeStep::Aggregate(AggregateStepDef {
            header: String::new(),
            correlation_key: None,
            completion_size: None,
            completion_timeout_ms: None,
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        });
        let err = validate_step(&step)
            .expect_err("aggregate without header and correlation_key must be rejected");
        assert!(
            matches!(err, CamelError::Config(_)),
            "expected Config error, got: {err:?}"
        );
        assert!(
            err.to_string().contains("correlation source"),
            "error must mention correlation source, got: {err}"
        );
    }

    #[test]
    fn aggregate_empty_correlation_key_is_rejected() {
        let step = DeclarativeStep::Aggregate(AggregateStepDef {
            header: "region".to_string(),
            correlation_key: Some(String::new()),
            completion_size: None,
            completion_timeout_ms: None,
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        });
        let err = validate_step(&step).expect_err("empty correlation_key must be rejected");
        assert!(
            err.to_string().contains("correlation_key cannot be empty"),
            "error must mention correlation_key cannot be empty, got: {err}"
        );
    }

    #[test]
    fn aggregate_header_only_passes_validation() {
        let step = DeclarativeStep::Aggregate(AggregateStepDef {
            header: "orderId".to_string(),
            correlation_key: None,
            completion_size: None,
            completion_timeout_ms: None,
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        });
        assert!(
            validate_step(&step).is_ok(),
            "header-only aggregate must pass validation"
        );
    }

    #[test]
    fn builder_path_lowers_correlation_key_expression() {
        let def = AggregateStepDef {
            header: "region".to_string(),
            correlation_key: Some("${header.orderId}".to_string()),
            completion_size: Some(2),
            completion_timeout_ms: None,
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        };
        let step = compile_aggregate_step(def).expect("must compile");
        let BuilderStep::Aggregate { config } = step else {
            panic!("expected Aggregate step");
        };
        assert!(
            matches!(
                config.correlation,
                CorrelationStrategy::Expression { ref expr, ref language }
                    if expr == "${header.orderId}" && language == "simple"
            ),
            "expected Expression correlation, got: {:?}",
            config.correlation
        );
    }

    #[test]
    fn builder_path_header_only_keeps_header_strategy() {
        let def = AggregateStepDef {
            header: "orderId".to_string(),
            correlation_key: None,
            completion_size: None,
            completion_timeout_ms: None,
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        };
        let step = compile_aggregate_step(def).expect("must compile");
        let BuilderStep::Aggregate { config } = step else {
            panic!("expected Aggregate step");
        };
        assert!(
            matches!(
                config.correlation,
                CorrelationStrategy::HeaderName(ref h) if h == "orderId"
            ),
            "expected HeaderName correlation, got: {:?}",
            config.correlation
        );
    }

    #[test]
    fn builder_path_expression_only_empty_header_lowers_expression() {
        let def = AggregateStepDef {
            header: String::new(),
            correlation_key: Some("${body.id}".to_string()),
            completion_size: None,
            completion_timeout_ms: None,
            completion_predicate: None,
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        };
        let step = compile_aggregate_step(def).expect("must compile");
        let BuilderStep::Aggregate { config } = step else {
            panic!("expected Aggregate step");
        };
        assert!(
            matches!(
                config.correlation,
                CorrelationStrategy::Expression { ref expr, ref language }
                    if expr == "${body.id}" && language == "simple"
            ),
            "expected Expression correlation, got: {:?}",
            config.correlation
        );
    }

    #[test]
    fn builder_path_predicate_error_no_longer_mentions_correlation_keys() {
        let def = AggregateStepDef {
            header: "region".to_string(),
            correlation_key: None,
            completion_size: None,
            completion_timeout_ms: None,
            completion_predicate: Some(make_predicate("true")),
            strategy: AggregateStrategyDef::CollectAll,
            max_buckets: None,
            max_bucket_size: None,
            bucket_ttl_ms: None,
            force_completion_on_stop: None,
            discard_on_timeout: None,
        };
        let err = compile_aggregate_step(def)
            .expect_err("completion_predicate must be rejected on the builder path");
        let msg = err.to_string();
        assert!(
            msg.contains("completion_predicate"),
            "error must mention completion_predicate, got: {msg}"
        );
        assert!(
            !msg.contains("correlation keys"),
            "error must not mention correlation keys, got: {msg}"
        );
    }

    #[test]
    fn test_zero_multicast_timeout_rejected() {
        let route = make_basic_route(
            "direct:start",
            vec![DeclarativeStep::Multicast(MulticastStepDef {
                steps: vec![],
                parallel: false,
                parallel_limit: None,
                stop_on_exception: false,
                timeout_ms: Some(0),
                aggregation: MulticastAggregationDef::LastWins,
            })],
        );
        assert_config_error(compile_declarative_route(route), "multicast");
    }

    #[test]
    fn test_zero_circuit_breaker_failure_threshold_rejected() {
        let mut route = make_basic_route("direct:start", vec![]);
        route.circuit_breaker = Some(DeclarativeCircuitBreaker {
            failure_threshold: 0,
            open_duration_ms: 5000,
            fallback: vec![],
        });
        assert_config_error(compile_declarative_route(route), "failure_threshold");
    }

    #[test]
    fn test_zero_circuit_breaker_open_duration_rejected() {
        let mut route = make_basic_route("direct:start", vec![]);
        route.circuit_breaker = Some(DeclarativeCircuitBreaker {
            failure_threshold: 3,
            open_duration_ms: 0,
            fallback: vec![],
        });
        assert_config_error(compile_declarative_route(route), "open_duration_ms");
    }

    #[test]
    fn test_zero_redelivery_max_attempts_rejected() {
        let mut route = make_basic_route("direct:start", vec![]);
        route.error_handler = Some(DeclarativeErrorHandler {
            dead_letter_channel: None,
            retry: Some(DeclarativeRedeliveryPolicy {
                max_attempts: 0,
                initial_delay_ms: 100,
                multiplier: 2.0,
                max_delay_ms: 1000,
                jitter_factor: 0.0,
            }),
            on_exceptions: None,
            use_original_message: false,
        });
        assert_config_error(compile_declarative_route(route), "max_attempts");
    }

    #[test]
    fn test_valid_route_passes_validation() {
        let route = make_basic_route(
            "direct:start",
            vec![
                DeclarativeStep::SetHeader(SetHeaderStepDef::literal("X-Trace", "123")),
                DeclarativeStep::To(ToStepDef::new("log:output")),
            ],
        );
        assert!(compile_declarative_route(route).is_ok());
    }

    struct TestPolicy;

    #[async_trait]
    impl camel_api::security_policy::SecurityPolicy for TestPolicy {
        async fn evaluate(
            &self,
            _exchange: &mut camel_api::Exchange,
            _auth: &camel_api::security_policy::AuthContext<'_>,
        ) -> Result<camel_api::security_policy::AuthorizationDecision, CamelError> {
            Ok(camel_api::security_policy::AuthorizationDecision::Granted {
                principal: camel_api::security_policy::Principal {
                    subject: "test".into(),
                    issuer: "test".into(),
                    audience: vec![],
                    scopes: vec![],
                    roles: vec![],
                    claims: serde_json::Value::Null,
                },
            })
        }
    }

    #[test]
    fn compile_security_policy_roles() {
        let auth = test_authenticator("test-user");
        let ctx = SecurityCompileContext::new(Some(auth), None);
        let def = DeclarativeSecurityPolicy::Roles {
            roles: vec!["admin".into()],
            all_required: true,
            credential_sources: None,
            provider: None,
            audiences: None,
        };
        let compiled = compile_security_policy(def, &ctx).unwrap();
        assert!(compiled.authenticator.is_some());
    }

    #[test]
    fn compile_security_policy_scopes() {
        let auth = test_authenticator("test-user");
        let ctx = SecurityCompileContext::new(Some(auth), None);
        let def = DeclarativeSecurityPolicy::Scopes {
            scopes: vec!["read".into()],
            all_required: false,
            credential_sources: None,
            provider: None,
            audiences: None,
        };
        let compiled = compile_security_policy(def, &ctx).unwrap();
        assert!(compiled.authenticator.is_some());
    }

    #[test]
    fn compile_security_policy_roles_without_authenticator_fails() {
        let ctx = SecurityCompileContext::default();
        let def = DeclarativeSecurityPolicy::Roles {
            roles: vec!["admin".into()],
            all_required: true,
            credential_sources: None,
            provider: None,
            audiences: None,
        };
        let result = compile_security_policy(def, &ctx);
        assert!(result.is_err());
    }

    #[test]
    fn require_authenticator_error_names_providers() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "direct:start".into(),
            route_id: "test".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: None,
            error_handler: None,
            circuit_breaker: None,
            security_policy: Some(DeclarativeSecurityPolicy::Roles {
                roles: vec!["admin".into()],
                all_required: true,
                credential_sources: None,
                provider: None,
                audiences: None,
            }),
            unit_of_work: None,
            steps: vec![DeclarativeStep::To(ToStepDef {
                uri: "log:info".into(),
            })],
            trace_attributes: None,
        };
        let msg = match compile_declarative_route(route) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("expected compile error for security_policy without authenticator"),
        };
        assert!(msg.contains("[security.keycloak]"), "got: {msg}");
        assert!(msg.contains("[security.oidc]"), "got: {msg}");
        assert!(msg.contains("[security.native]"), "got: {msg}");
    }

    #[test]
    fn compile_security_policy_ref_from_registry() {
        let registry = std::sync::Arc::new(camel_auth::SecurityPolicyRegistry::new());
        registry.register("my-policy", std::sync::Arc::new(TestPolicy));
        let ctx = SecurityCompileContext::new(None, Some(registry));
        let def = DeclarativeSecurityPolicy::Ref {
            name: "my-policy".into(),
        };
        let compiled = compile_security_policy(def, &ctx).unwrap();
        assert!(compiled.authenticator.is_none());
    }

    #[test]
    fn compile_security_policy_ref_missing_from_registry() {
        let registry = std::sync::Arc::new(camel_auth::SecurityPolicyRegistry::new());
        let ctx = SecurityCompileContext::new(None, Some(registry));
        let def = DeclarativeSecurityPolicy::Ref {
            name: "nonexistent".into(),
        };
        let result = compile_security_policy(def, &ctx);
        assert!(result.is_err());
    }

    #[test]
    fn compile_security_policy_ref_without_registry_fails() {
        let ctx = SecurityCompileContext::default();
        let def = DeclarativeSecurityPolicy::Ref {
            name: "my-policy".into(),
        };
        let result = compile_security_policy(def, &ctx);
        assert!(result.is_err());
    }

    #[test]
    fn compile_security_policy_wasm_resolves_from_registry() {
        let registry = std::sync::Arc::new(camel_auth::SecurityPolicyRegistry::new());
        registry.register("plugin.wasm", std::sync::Arc::new(TestPolicy));
        let ctx = SecurityCompileContext::new(None, Some(registry));
        let def = DeclarativeSecurityPolicy::Wasm {
            path: "plugin.wasm".into(),
            config: Default::default(),
        };
        let compiled = compile_security_policy(def, &ctx).unwrap();
        assert!(compiled.authenticator.is_none());
    }

    #[test]
    fn compile_security_policy_wasm_with_yaml_config_rejected() {
        let registry = std::sync::Arc::new(camel_auth::SecurityPolicyRegistry::new());
        registry.register("plugin.wasm", std::sync::Arc::new(TestPolicy));
        let ctx = SecurityCompileContext::new(None, Some(registry));
        let mut config: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        config.insert("ldap_url".to_string(), "ldap://corp".to_string());
        let def = DeclarativeSecurityPolicy::Wasm {
            path: "plugin.wasm".into(),
            config,
        };
        let result = compile_security_policy(def, &ctx);
        assert!(result.is_err(), "expected error for non-empty config");
        let err_msg = match result {
            Err(e) => e.to_string(),
            Ok(_) => unreachable!(),
        };
        assert!(
            err_msg.contains("ADR-0014 §4"),
            "error must cite ADR-0014 §4, got: {err_msg}"
        );
        assert!(
            err_msg.contains("Camel.toml"),
            "error must point to Camel.toml, got: {err_msg}"
        );
    }

    #[test]
    fn compile_security_policy_wasm_missing_registry_returns_error() {
        let ctx = SecurityCompileContext::default();
        let def = DeclarativeSecurityPolicy::Wasm {
            path: "plugin.wasm".into(),
            config: Default::default(),
        };
        let result = compile_security_policy(def, &ctx);
        assert!(result.is_err());
    }

    #[test]
    fn compile_security_policy_wasm_not_in_registry_returns_error() {
        let registry = std::sync::Arc::new(camel_auth::SecurityPolicyRegistry::new());
        let ctx = SecurityCompileContext::new(None, Some(registry));
        let def = DeclarativeSecurityPolicy::Wasm {
            path: "missing.wasm".into(),
            config: Default::default(),
        };
        let result = compile_security_policy(def, &ctx);
        assert!(result.is_err());
    }

    #[test]
    fn compile_security_policy_permission_from_registry() {
        use camel_auth::{PermissionDecision, PermissionEvaluator, PermissionRequest};

        struct GrantEvaluator;
        #[async_trait::async_trait]
        impl PermissionEvaluator for GrantEvaluator {
            async fn evaluate(
                &self,
                _request: PermissionRequest,
            ) -> Result<PermissionDecision, camel_auth::AuthError> {
                Ok(PermissionDecision::Granted)
            }
        }

        let eval_reg = std::sync::Arc::new(camel_auth::PermissionEvaluatorRegistry::new());
        eval_reg.register("keycloak-uma", std::sync::Arc::new(GrantEvaluator));
        let ctx = SecurityCompileContext::default().with_evaluator_registry(eval_reg);
        let def = DeclarativeSecurityPolicy::Permission {
            policy: "keycloak-uma".into(),
            resource: camel_auth::PermissionValueSource::Header("x-resource".into()),
            action: camel_auth::PermissionValueSource::Header("x-action".into()),
            scopes: vec![],
            context: camel_auth::PermissionContextConfig::default(),
            cache_ttl_secs: Some(60),
            cache_negative_ttl_secs: None,
        };
        let compiled = compile_security_policy(def, &ctx).unwrap();
        assert!(compiled.authenticator.is_none());
    }

    #[test]
    fn compile_security_policy_permission_missing_from_registry() {
        let eval_reg = std::sync::Arc::new(camel_auth::PermissionEvaluatorRegistry::new());
        let ctx = SecurityCompileContext::default().with_evaluator_registry(eval_reg);
        let def = DeclarativeSecurityPolicy::Permission {
            policy: "nonexistent".into(),
            resource: camel_auth::PermissionValueSource::Header("x-resource".into()),
            action: camel_auth::PermissionValueSource::Header("x-action".into()),
            scopes: vec![],
            context: camel_auth::PermissionContextConfig::default(),
            cache_ttl_secs: None,
            cache_negative_ttl_secs: None,
        };
        let result = compile_security_policy(def, &ctx);
        assert!(result.is_err());
    }

    #[test]
    fn compile_security_policy_permission_without_registry_fails() {
        let ctx = SecurityCompileContext::default();
        let def = DeclarativeSecurityPolicy::Permission {
            policy: "keycloak-uma".into(),
            resource: camel_auth::PermissionValueSource::Header("x-resource".into()),
            action: camel_auth::PermissionValueSource::Header("x-action".into()),
            scopes: vec![],
            context: camel_auth::PermissionContextConfig::default(),
            cache_ttl_secs: None,
            cache_negative_ttl_secs: None,
        };
        let result = compile_security_policy(def, &ctx);
        assert!(result.is_err());
    }

    #[test]
    fn compile_security_policy_sets_both_policy_and_authenticator() {
        let auth = test_authenticator("test-user");
        let ctx = SecurityCompileContext::new(Some(auth), None);
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "direct:start".into(),
            route_id: "test".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: None,
            error_handler: None,
            circuit_breaker: None,
            security_policy: Some(DeclarativeSecurityPolicy::Roles {
                roles: vec!["admin".into()],
                all_required: true,
                credential_sources: None,
                provider: None,
                audiences: None,
            }),
            unit_of_work: None,
            steps: vec![DeclarativeStep::To(ToStepDef {
                uri: "log:info".into(),
            })],
            trace_attributes: None,
        };
        let def = compile_declarative_route_with_stream_cache_threshold(route, 1024, ctx).unwrap();
        assert!(def.security_policy_config().is_some());
        assert!(def.security_authenticator().is_some());
    }

    #[test]
    fn compile_declarative_route_to_canonical_rejects_security_policy() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "direct:start".into(),
            route_id: "test".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: None,
            error_handler: None,
            circuit_breaker: None,
            security_policy: Some(DeclarativeSecurityPolicy::Roles {
                roles: vec!["admin".into()],
                all_required: true,
                credential_sources: None,
                provider: None,
                audiences: None,
            }),
            unit_of_work: None,
            steps: vec![DeclarativeStep::To(ToStepDef {
                uri: "log:info".into(),
            })],
            trace_attributes: None,
        };
        let result = compile_declarative_route_to_canonical(route, false);
        assert!(result.is_err());
    }

    #[test]
    fn compile_stream_split_tar_formats_to_canonical() {
        for (format, expected) in [
            (camel_api::StreamSplitFormat::Tar, "tar"),
            (camel_api::StreamSplitFormat::TarGz, "tar.gz"),
        ] {
            let route = DeclarativeRoute {
                http_error_mapping: None,
                from: "direct:start".into(),
                route_id: "tar-canonical".into(),
                auto_startup: true,
                startup_order: 0,
                concurrency: None,
                error_handler: None,
                circuit_breaker: None,
                security_policy: None,
                unit_of_work: None,
                steps: vec![DeclarativeStep::Split(SplitStepDef {
                    expression: SplitExpressionDef::Stream(camel_api::StreamSplitConfig {
                        format: format.clone(),
                        max_record_bytes: 1024 * 1024,
                        batch_size: 1,
                        chunk_size: None,
                        max_parts: None,
                        max_part_size: None,
                        content_types: None,
                        include_origin: true,
                    }),
                    aggregation: SplitAggregationDef::LastWins,
                    parallel: false,
                    parallel_limit: None,
                    trace_item_threshold: None,
                    stop_on_exception: false,
                    steps: vec![],
                })],
                trace_attributes: None,
            };
            let (spec, _) = compile_declarative_route_to_canonical(route, false).unwrap();
            let CanonicalStepSpec::Split { expression, .. } = &spec.steps[0] else {
                panic!("expected Split canonical step");
            };
            let CanonicalSplitExpressionSpec::Stream(config) = expression else {
                panic!("expected Stream canonical expression");
            };
            assert_eq!(config.format, format);
            let json = serde_json::to_string(&spec).unwrap();
            assert!(
                json.contains(&format!("\"format\":\"{expected}\"")),
                "canonical JSON must preserve '{expected}', got {json}"
            );
        }
    }

    #[test]
    fn compile_declarative_route_to_canonical_rejects_error_handler() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "direct:start".into(),
            route_id: "test".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: None,
            error_handler: Some(DeclarativeErrorHandler {
                dead_letter_channel: Some("log:dlq".into()),
                retry: None,
                on_exceptions: None,
                use_original_message: false,
            }),
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: None,
            steps: vec![DeclarativeStep::To(ToStepDef {
                uri: "log:info".into(),
            })],
            trace_attributes: None,
        };
        let err = compile_declarative_route_to_canonical(route, false).expect_err("expected error");
        assert!(err.to_string().contains("error_handler"));
    }

    #[test]
    fn compile_declarative_route_to_canonical_rejects_unit_of_work() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "direct:start".into(),
            route_id: "test".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: None,
            error_handler: None,
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: Some(camel_api::UnitOfWorkConfig {
                on_complete: Some("log:done".into()),
                on_failure: None,
            }),
            steps: vec![DeclarativeStep::To(ToStepDef {
                uri: "log:info".into(),
            })],
            trace_attributes: None,
        };
        let err = compile_declarative_route_to_canonical(route, false).expect_err("expected error");
        assert!(err.to_string().contains("unit_of_work"));
    }

    #[test]
    fn compile_declarative_route_to_canonical_propagates_v2_fields() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "direct:start".into(),
            route_id: "test".into(),
            auto_startup: false,
            startup_order: 42,
            concurrency: Some(DeclarativeConcurrency::Concurrent { max: Some(4) }),
            error_handler: None,
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: None,
            steps: vec![DeclarativeStep::To(ToStepDef {
                uri: "log:info".into(),
            })],
            trace_attributes: None,
        };
        let (spec, loss_report) =
            compile_declarative_route_to_canonical(route, false).expect("should succeed");
        assert!(loss_report.is_none());
        assert_eq!(spec.auto_startup, Some(false));
        assert_eq!(spec.startup_order, Some(42));
        assert_eq!(
            spec.concurrency,
            Some(CanonicalConcurrencySpec::Concurrent { max: 4 })
        );
    }

    #[test]
    fn compile_declarative_route_to_canonical_lossy_drops_error_handler() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "direct:start".into(),
            route_id: "test".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: None,
            error_handler: Some(DeclarativeErrorHandler {
                dead_letter_channel: Some("log:dlq".into()),
                retry: None,
                on_exceptions: None,
                use_original_message: false,
            }),
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: None,
            steps: vec![DeclarativeStep::To(ToStepDef {
                uri: "log:info".into(),
            })],
            trace_attributes: None,
        };
        let (spec, loss_report) =
            compile_declarative_route_to_canonical(route, true).expect("should succeed");
        assert!(spec.auto_startup.is_some());
        let report = loss_report.expect("expected loss report");
        assert_eq!(report.dropped_fields.len(), 1);
        assert_eq!(report.dropped_fields[0].field, "error_handler");
    }

    #[test]
    fn compile_canonical_route_respects_auto_startup_false() {
        use camel_api::runtime::CanonicalStepSpec;
        let spec = CanonicalRouteSpec {
            route_id: "test".into(),
            from: "direct:start".into(),
            steps: vec![CanonicalStepSpec::Stop],
            circuit_breaker: None,
            auto_startup: Some(false),
            startup_order: None,
            concurrency: None,
            version: camel_api::CANONICAL_CONTRACT_VERSION,
        };
        let def = compile_canonical_route(spec, 1024).expect("should succeed");
        assert!(!def.auto_startup());
    }

    #[test]
    fn compile_canonical_route_respects_startup_order() {
        use camel_api::runtime::CanonicalStepSpec;
        let spec = CanonicalRouteSpec {
            route_id: "test".into(),
            from: "direct:start".into(),
            steps: vec![CanonicalStepSpec::Stop],
            circuit_breaker: None,
            auto_startup: None,
            startup_order: Some(42),
            concurrency: None,
            version: camel_api::CANONICAL_CONTRACT_VERSION,
        };
        let def = compile_canonical_route(spec, 1024).expect("should succeed");
        assert_eq!(def.startup_order(), 42);
    }

    #[test]
    fn compile_canonical_route_respects_concurrency() {
        use camel_api::runtime::CanonicalStepSpec;
        let spec = CanonicalRouteSpec {
            route_id: "test".into(),
            from: "direct:start".into(),
            steps: vec![CanonicalStepSpec::Stop],
            circuit_breaker: None,
            auto_startup: None,
            startup_order: None,
            concurrency: Some(CanonicalConcurrencySpec::Concurrent { max: 4 }),
            version: camel_api::CANONICAL_CONTRACT_VERSION,
        };
        let def = compile_canonical_route(spec, 1024).expect("should succeed");
        assert_eq!(
            def.concurrency_override(),
            Some(&ConcurrencyModel::Concurrent { max: Some(4) })
        );
    }

    #[test]
    fn compile_canonical_route_defaults_auto_startup_true() {
        use camel_api::runtime::CanonicalStepSpec;
        let spec = CanonicalRouteSpec {
            route_id: "test".into(),
            from: "direct:start".into(),
            steps: vec![CanonicalStepSpec::Stop],
            circuit_breaker: None,
            auto_startup: None,
            startup_order: None,
            concurrency: None,
            version: camel_api::CANONICAL_CONTRACT_VERSION,
        };
        let def = compile_canonical_route(spec, 1024).expect("should succeed");
        assert!(def.auto_startup());
    }

    #[test]
    fn compile_declarative_route_to_canonical_lossy_drops_unit_of_work() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "timer:tick".into(),
            route_id: "r1".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: None,
            error_handler: None,
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: Some(camel_api::UnitOfWorkConfig {
                on_complete: Some("log:done".into()),
                on_failure: None,
            }),
            steps: vec![],
            trace_attributes: None,
        };
        let (spec, report) = compile_declarative_route_to_canonical(route, true).unwrap();
        assert_eq!(spec.route_id, "r1");
        let report = report.unwrap();
        assert!(
            report
                .dropped_fields
                .iter()
                .any(|f| f.field == "unit_of_work")
        );
    }

    #[test]
    fn compile_declarative_route_to_canonical_rejects_unbounded_concurrency() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "timer:tick".into(),
            route_id: "r1".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: Some(DeclarativeConcurrency::Concurrent { max: None }),
            error_handler: None,
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: None,
            steps: vec![],
            trace_attributes: None,
        };
        let err = compile_declarative_route_to_canonical(route, false)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("unbounded") || err.contains("max=None"),
            "{err}"
        );
    }

    #[test]
    fn compile_declarative_route_to_canonical_lossy_drops_multiple_fields() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "timer:tick".into(),
            route_id: "r1".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: None,
            error_handler: Some(DeclarativeErrorHandler {
                dead_letter_channel: Some("log:dlq".into()),
                retry: None,
                on_exceptions: None,
                use_original_message: false,
            }),
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: Some(camel_api::UnitOfWorkConfig {
                on_complete: Some("log:done".into()),
                on_failure: None,
            }),
            steps: vec![],
            trace_attributes: None,
        };
        let (spec, report) = compile_declarative_route_to_canonical(route, true).unwrap();
        assert_eq!(spec.route_id, "r1");
        let report = report.unwrap();
        assert_eq!(report.dropped_fields.len(), 2);
        let fields: Vec<&str> = report.dropped_fields.iter().map(|f| f.field).collect();
        assert!(fields.contains(&"error_handler"));
        assert!(fields.contains(&"unit_of_work"));
    }

    #[test]
    fn compile_declarative_route_to_canonical_lossy_drops_unbounded_concurrency() {
        let route = DeclarativeRoute {
            http_error_mapping: None,
            from: "timer:tick".into(),
            route_id: "r1".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: Some(DeclarativeConcurrency::Concurrent { max: None }),
            error_handler: None,
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: None,
            steps: vec![],
            trace_attributes: None,
        };
        let (spec, report) = compile_declarative_route_to_canonical(route, true).unwrap();
        assert_eq!(spec.route_id, "r1");
        assert!(spec.concurrency.is_none());
        let report = report.unwrap();
        assert!(
            report
                .dropped_fields
                .iter()
                .any(|f| f.field == "concurrency.max")
        );
    }

    #[test]
    fn declarative_stop_emits_builder_step_stop_not_stop_service() {
        let step = compile_declarative_step(DeclarativeStep::Stop).unwrap();
        assert!(
            matches!(step, BuilderStep::Stop),
            "DSL Stop must emit BuilderStep::Stop, got: {:?}",
            step
        );
    }

    #[test]
    fn loop_count_above_max_is_rejected_by_validate_step() {
        use camel_api::loop_eip::MAX_LOOP_ITERATIONS;

        let step = DeclarativeStep::Loop(LoopStepDef {
            count: Some(MAX_LOOP_ITERATIONS + 1),
            while_predicate: None,
            steps: vec![],
            max_iterations: None,
        });
        let result = validate_step(&step);
        let err = result.expect_err("count above MAX must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("max_iterations"),
            "error must mention max_iterations, got: {msg}"
        );
    }

    #[test]
    fn loop_max_iterations_zero_rejected() {
        let step = DeclarativeStep::Loop(LoopStepDef {
            count: None,
            while_predicate: Some(make_predicate("${header.go} == true")),
            steps: vec![],
            max_iterations: Some(0),
        });
        let err = validate_step(&step).expect_err("max_iterations 0 must reject");
        assert!(
            err.to_string().contains("max_iterations must be > 0"),
            "error must mention max_iterations > 0, got: {err}"
        );
    }

    #[test]
    fn compile_unmarshal_with_json_config() {
        let step = DeclarativeStep::Unmarshal(DataFormatDef {
            format: "json".into(),
            schema: None,
            config: Some(serde_json::json!({"max_bytes": 67108864})),
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(result.is_ok(), "should compile with config: {:?}", result);
    }

    #[test]
    fn compile_unmarshal_with_xml_config() {
        let step = DeclarativeStep::Unmarshal(DataFormatDef {
            format: "xml".into(),
            schema: None,
            config: Some(serde_json::json!({"max_depth": 250})),
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(
            result.is_ok(),
            "should compile xml with config: {:?}",
            result
        );
    }

    #[test]
    fn compile_unmarshal_with_csv_config() {
        let step = DeclarativeStep::Unmarshal(DataFormatDef {
            format: "csv".into(),
            schema: None,
            config: Some(serde_json::json!({"delimiter": "|", "max_records": 5000000})),
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(
            result.is_ok(),
            "should compile csv with config: {:?}",
            result
        );
    }

    #[test]
    fn compile_unmarshal_with_zip_config() {
        let step = DeclarativeStep::Unmarshal(DataFormatDef {
            format: "zip".into(),
            schema: None,
            config: Some(serde_json::json!({"max_decompressed_size": 2147483648u64})),
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(
            result.is_ok(),
            "should compile zip with config: {:?}",
            result
        );
    }

    #[test]
    fn compile_marshal_protobuf_with_config_rejected() {
        let step = DeclarativeStep::Marshal(DataFormatDef {
            format: "protobuf:some.proto#SomeMessage".into(),
            schema: None,
            config: Some(serde_json::json!({"any_key": 1})),
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(result.is_err(), "protobuf marshal + config should fail");
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("does not support 'config'"),
            "msg should mention config rejection: {msg}"
        );
    }

    #[test]
    fn compile_unmarshal_with_typo_in_config_fails() {
        let step = DeclarativeStep::Unmarshal(DataFormatDef {
            format: "json".into(),
            schema: None,
            config: Some(serde_json::json!({"max_byte": 100})),
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(result.is_err(), "typo should fail at compile time");
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("invalid config"), "msg: {msg}");
    }

    #[test]
    fn compile_protobuf_with_config_rejected() {
        // protobuf format does not support 'config' — must fail at compile time.
        let step = DeclarativeStep::Unmarshal(DataFormatDef {
            format: "protobuf:some.proto#SomeMessage".into(),
            schema: None,
            config: Some(serde_json::json!({"any_key": 1})),
            request_borne: false,
        });
        let result = compile_declarative_step(step);
        assert!(result.is_err(), "protobuf + config should fail");
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("does not support 'config'"),
            "msg should mention config rejection: {msg}"
        );
    }

    // ── Cache step compile tests ──

    #[test]
    fn cache_step_compiles_declarative_to_canonical() {
        let step = DeclarativeStep::Cache(CacheStepDef {
            repository: Some("redis".into()),
            key: LanguageExpressionDef {
                language: "simple".into(),
                source: "${header.cacheKey}".into(),
            },
            ttl: Some("60s".into()),
            max_entry_bytes: Some(65536),
            coalesce_misses: false,
            on_miss: vec![DeclarativeStep::To(ToStepDef::new("http:backend"))],
        });
        let canonical = compile_declarative_step_to_canonical(step).unwrap();
        match canonical {
            CanonicalStepSpec::Cache {
                repository,
                key,
                ttl,
                max_entry_bytes,
                coalesce_misses,
                on_miss,
            } => {
                assert_eq!(repository.as_deref(), Some("redis"));
                assert_eq!(key, "${header.cacheKey}");
                assert_eq!(ttl.as_deref(), Some("60s"));
                assert_eq!(max_entry_bytes, Some(65536));
                assert_eq!(coalesce_misses, None);
                assert_eq!(on_miss.len(), 1);
            }
            other => panic!("expected Cache, got {other:?}"),
        }
    }

    #[test]
    fn cache_invalidate_and_peek_stale_compile() {
        let invalidate = DeclarativeStep::CacheInvalidate(CacheInvalidateStepDef {
            repository: Some("redis".into()),
            key: Some(LanguageExpressionDef {
                language: "simple".into(),
                source: "${header.key}".into(),
            }),
            key_prefix: None,
        });
        let canonical = compile_declarative_step_to_canonical(invalidate).unwrap();
        assert!(matches!(
            canonical,
            CanonicalStepSpec::CacheInvalidate { .. }
        ));

        let peek = DeclarativeStep::CachePeekStale(CachePeekStaleStepDef {
            repository: None,
            key: LanguageExpressionDef {
                language: "simple".into(),
                source: "${header.key}".into(),
            },
            on_miss: None,
        });
        let canonical = compile_declarative_step_to_canonical(peek).unwrap();
        assert!(matches!(
            canonical,
            CanonicalStepSpec::CachePeekStale { .. }
        ));
    }

    #[test]
    fn cache_invalidate_prefix_compiles() {
        let step = DeclarativeStep::CacheInvalidate(CacheInvalidateStepDef {
            repository: None,
            key: None,
            key_prefix: Some(LanguageExpressionDef {
                language: "simple".into(),
                source: "ns:".into(),
            }),
        });
        let canonical = compile_declarative_step_to_canonical(step).unwrap();
        match canonical {
            CanonicalStepSpec::CacheInvalidate {
                key, key_prefix, ..
            } => {
                assert!(key.is_none(), "key must be None for prefix invalidation");
                assert_eq!(key_prefix.as_deref(), Some("ns:"));
            }
            other => panic!("expected CacheInvalidate, got {other:?}"),
        }
    }

    #[test]
    fn cache_invalidate_both_or_neither_rejected_at_dsl_compile() {
        let make = |key: Option<&str>, key_prefix: Option<&str>| {
            DeclarativeStep::CacheInvalidate(CacheInvalidateStepDef {
                repository: None,
                key: key.map(|k| LanguageExpressionDef {
                    language: "simple".into(),
                    source: k.into(),
                }),
                key_prefix: key_prefix.map(|p| LanguageExpressionDef {
                    language: "simple".into(),
                    source: p.into(),
                }),
            })
        };
        for step in [make(Some("k"), Some("ns:")), make(None, None)] {
            let err = compile_declarative_step(step).unwrap_err().to_string();
            assert!(
                err.contains("exactly one of"),
                "error should name the exactly-one rule, got: {err}"
            );
        }
    }

    #[test]
    fn cache_invalidate_empty_key_rejected_at_dsl_compile() {
        let make = |key: Option<&str>, key_prefix: Option<&str>| {
            DeclarativeStep::CacheInvalidate(CacheInvalidateStepDef {
                repository: None,
                key: key.map(|k| LanguageExpressionDef {
                    language: "simple".into(),
                    source: k.into(),
                }),
                key_prefix: key_prefix.map(|p| LanguageExpressionDef {
                    language: "simple".into(),
                    source: p.into(),
                }),
            })
        };
        for step in [make(Some(""), None), make(None, Some(""))] {
            let err = compile_declarative_step(step).unwrap_err().to_string();
            assert!(
                err.contains("must not be empty"),
                "empty key/key_prefix must be rejected at compile, got: {err}"
            );
        }
    }

    #[test]
    fn cache_coalesce_misses_compiles() {
        let with = DeclarativeStep::Cache(CacheStepDef {
            repository: None,
            key: LanguageExpressionDef {
                language: "simple".into(),
                source: "k".into(),
            },
            ttl: None,
            max_entry_bytes: None,
            coalesce_misses: true,
            on_miss: vec![],
        });
        let canonical = compile_declarative_step_to_canonical(with).unwrap();
        match canonical {
            CanonicalStepSpec::Cache {
                coalesce_misses, ..
            } => {
                assert_eq!(coalesce_misses, Some(true));
            }
            other => panic!("expected Cache, got {other:?}"),
        }

        let without = DeclarativeStep::Cache(CacheStepDef {
            repository: None,
            key: LanguageExpressionDef {
                language: "simple".into(),
                source: "k".into(),
            },
            ttl: None,
            max_entry_bytes: None,
            coalesce_misses: false,
            on_miss: vec![],
        });
        let canonical = compile_declarative_step_to_canonical(without).unwrap();
        match canonical {
            CanonicalStepSpec::Cache {
                coalesce_misses, ..
            } => {
                assert_eq!(coalesce_misses, None);
            }
            other => panic!("expected Cache, got {other:?}"),
        }
    }

    #[test]
    fn cache_clear_and_stats_compile() {
        let clear = DeclarativeStep::CacheClear(CacheClearStepDef {
            repository: Some("memory".into()),
        });
        let canonical = compile_declarative_step_to_canonical(clear).unwrap();
        match canonical {
            CanonicalStepSpec::CacheClear { repository } => {
                assert_eq!(repository.as_deref(), Some("memory"));
            }
            other => panic!("expected CacheClear, got {other:?}"),
        }

        let stats = DeclarativeStep::CacheStats(CacheStatsStepDef { repository: None });
        let canonical = compile_declarative_step_to_canonical(stats).unwrap();
        match canonical {
            CanonicalStepSpec::CacheStats { repository } => {
                assert!(repository.is_none());
            }
            other => panic!("expected CacheStats, got {other:?}"),
        }
    }

    #[test]
    fn cache_peek_stale_on_miss_default_is_stop() {
        let step = DeclarativeStep::CachePeekStale(CachePeekStaleStepDef {
            repository: None,
            key: LanguageExpressionDef {
                language: "simple".into(),
                source: "${header.key}".into(),
            },
            on_miss: None,
        });
        let compiled = compile_declarative_step(step).unwrap();
        match compiled {
            BuilderStep::CachePeekStale { on_miss, .. } => {
                assert_eq!(on_miss, camel_processor::PeekStaleMissPolicy::Stop);
            }
            other => panic!("expected CachePeekStale, got {other:?}"),
        }
    }

    #[test]
    fn cache_peek_stale_on_miss_continue_compiles() {
        let step = DeclarativeStep::CachePeekStale(CachePeekStaleStepDef {
            repository: None,
            key: LanguageExpressionDef {
                language: "simple".into(),
                source: "${header.key}".into(),
            },
            on_miss: Some("continue".into()),
        });
        let compiled = compile_declarative_step(step).unwrap();
        match compiled {
            BuilderStep::CachePeekStale { on_miss, .. } => {
                assert_eq!(on_miss, camel_processor::PeekStaleMissPolicy::Continue);
            }
            other => panic!("expected CachePeekStale, got {other:?}"),
        }
    }

    #[test]
    fn cache_peek_stale_on_miss_invalid_rejected() {
        let step = DeclarativeStep::CachePeekStale(CachePeekStaleStepDef {
            repository: None,
            key: LanguageExpressionDef {
                language: "simple".into(),
                source: "${header.key}".into(),
            },
            on_miss: Some("skip".into()),
        });
        let err = compile_declarative_step(step).unwrap_err().to_string();
        assert!(
            err.contains("must be \"stop\" or \"continue\""),
            "error should name allowed set, got: {err}"
        );
        assert!(
            err.contains("'skip'"),
            "error should name the offending on_miss value, got: {err}"
        );
    }

    // ── idempotent_consumer: on_missing_key + eager rollback default ──

    fn idempotent_step(
        steps: &[BuilderStep],
        index: usize,
    ) -> (
        &bool,
        &bool,
        &camel_processor::OnMissingKey,
        &Option<String>,
    ) {
        match &steps[index] {
            BuilderStep::IdempotentConsumer {
                eager,
                remove_on_failure,
                on_missing_key,
                namespace,
                ..
            } => (eager, remove_on_failure, on_missing_key, namespace),
            other => panic!("expected IdempotentConsumer, got {other:?}"),
        }
    }

    #[test]
    fn dsl_accepts_on_missing_key_fail_and_process() {
        for (raw, expected) in [
            ("fail", camel_processor::OnMissingKey::Fail),
            ("process", camel_processor::OnMissingKey::Process),
        ] {
            let yaml = format!(
                r#"
routes:
  - id: idem-on-missing
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${{header.messageId}}"
          on_missing_key: "{raw}"
          steps:
            - to: "log:info"
"#
            );
            let routes = crate::yaml::parse_yaml(&yaml).expect("valid on_missing_key must parse");
            let (_, _, on_missing_key, _) = idempotent_step(routes[0].steps(), 0);
            assert_eq!(*on_missing_key, expected, "on_missing_key: {raw}");
        }
    }

    #[test]
    fn dsl_rejects_invalid_on_missing_key_value() {
        let yaml = r#"
routes:
  - id: idem-on-missing-bad
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${header.messageId}"
          on_missing_key: "skip"
          steps:
            - to: "log:info"
"#;
        let Err(err) = crate::yaml::parse_yaml(yaml) else {
            panic!("invalid on_missing_key must be rejected");
        };
        let err = err.to_string();
        assert!(
            err.contains("on_missing_key"),
            "error must name the field, got: {err}"
        );
        assert!(
            err.contains("\"fail\" or \"process\""),
            "error must name the accepted values, got: {err}"
        );
    }

    #[test]
    fn dsl_rejects_unknown_idempotent_field() {
        let yaml = r#"
routes:
  - id: idem-unknown
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${header.messageId}"
          on_duplicate: true
          steps:
            - to: "log:info"
"#;
        let Err(err) = crate::yaml::parse_yaml(yaml) else {
            panic!("unknown idempotent field must be rejected");
        };
        let err = err.to_string();
        assert!(
            err.contains("steps"),
            "route parsing must reject the unknown field, got: {err}"
        );

        // `RouteDslStep` is an untagged enum, which collapses the inner serde
        // error at route level; pin `deny_unknown_fields` on the typed body.
        let body = r#"
idempotent_consumer:
  repository: memory
  expression: "${header.messageId}"
  on_duplicate: true
"#;
        let typed =
            noyalib::compat::serde_yaml::from_str::<crate::route_ast::IdempotentConsumerStep>(body);
        let Err(typed) = typed else {
            panic!("typed idempotent_consumer body must reject on_duplicate");
        };
        let typed = typed.to_string();
        assert!(
            typed.contains("unknown field"),
            "expected an unknown-field error, got: {typed}"
        );
        assert!(
            typed.contains("on_duplicate"),
            "expected the unknown field to be named, got: {typed}"
        );
    }

    #[test]
    fn namespace_compile_accepts_valid_values() {
        let values = vec![
            "billing".to_string(),
            "a".repeat(64),
            "a.b-c_d".to_string(),
            "A9._-".to_string(),
        ];
        for raw in values {
            let yaml = format!(
                r#"
routes:
  - id: idem-valid-namespace
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${{header.messageId}}"
          namespace: "{raw}"
          steps:
            - to: "log:info"
"#
            );
            let routes = crate::yaml::parse_yaml(&yaml)
                .unwrap_or_else(|e| panic!("valid namespace {raw:?} must compile: {e}"));
            let (_, _, _, namespace) = idempotent_step(routes[0].steps(), 0);
            assert_eq!(
                namespace.as_deref(),
                Some(raw.as_str()),
                "compiled namespace: {raw:?}"
            );
        }
    }

    #[test]
    fn invalid_namespace_fails_at_compile() {
        let values = [
            "".to_string(),
            " ".to_string(),
            "a:b".to_string(),
            "a".repeat(65),
            "a/b".to_string(),
        ];
        for raw in values {
            let yaml = format!(
                r#"
routes:
  - id: idem-bad-namespace
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${{header.messageId}}"
          namespace: "{raw}"
          steps:
            - to: "log:info"
"#
            );
            let mut routes = crate::yaml::parse_yaml_to_declarative(&yaml)
                .expect("namespace parse must succeed; compile is the validation gate");
            let step = routes.remove(0).steps.remove(0);
            assert!(
                matches!(&step, DeclarativeStep::IdempotentConsumer(_)),
                "expected IdempotentConsumer, got {step:?}"
            );
            let err = compile_declarative_step(step)
                .expect_err("invalid namespace must fail at compile")
                .to_string();
            assert!(
                err.contains("namespace"),
                "error must name the field for {raw:?}, got: {err}"
            );
            assert!(
                err.contains("^[A-Za-z0-9._-]{1,64}$"),
                "error must name the accepted shape for {raw:?}, got: {err}"
            );
        }
    }

    // ── idempotent_consumer: reservation_ttl knob (ADR-0105) ──

    fn idempotent_reservation_ttl(steps: &[BuilderStep], index: usize) -> &Option<String> {
        match &steps[index] {
            BuilderStep::IdempotentConsumer {
                reservation_ttl, ..
            } => reservation_ttl,
            other => panic!("expected IdempotentConsumer, got {other:?}"),
        }
    }

    #[test]
    fn reservation_ttl_field_parses_into_compiled_step() {
        let yaml = r#"
routes:
  - id: idem-reservation-ttl
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${header.messageId}"
          reservation_ttl: "30s"
          steps:
            - to: "log:info"
"#;
        let routes = crate::yaml::parse_yaml(yaml).expect("valid reservation_ttl must compile");
        assert_eq!(
            idempotent_reservation_ttl(routes[0].steps(), 0).as_deref(),
            Some("30s"),
            "the DSL field must reach the compiled BuilderStep verbatim"
        );
    }

    #[test]
    fn reservation_ttl_absent_defaults_in_compiler() {
        let yaml = r#"
routes:
  - id: idem-reservation-ttl-absent
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${header.messageId}"
          steps:
            - to: "log:info"
"#;
        let routes = crate::yaml::parse_yaml(yaml).expect("absent reservation_ttl must compile");
        assert_eq!(
            *idempotent_reservation_ttl(routes[0].steps(), 0),
            None,
            "absent reservation_ttl stays None; the camel-core step compiler resolves it to \
             DEFAULT_RESERVATION_TTL (pinned by the processor-level ttl_reaches_claim_default)"
        );
    }

    /// Validation lives in the camel-core step compiler (`parse_reservation_ttl`,
    /// one single source per Task 1.3); the DSL load path is the public seam
    /// that surfaces it, so this test drives a real context registration.
    #[tokio::test]
    async fn reservation_ttl_invalid_rejected_at_compile_naming_field() {
        let mut ctx = camel_core::CamelContext::builder()
            .build()
            .await
            .expect("build context");
        ctx.register_component(camel_component_direct::DirectComponent::new());

        for raw in ["abc", "0s", "25h"] {
            let yaml = format!(
                r#"
routes:
  - id: idem-reservation-ttl-bad
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${{header.messageId}}"
          reservation_ttl: "{raw}"
          steps:
            - to: "log:info"
"#
            );
            let routes = crate::yaml::parse_yaml(&yaml)
                .expect("TTL validation belongs to the camel-core step compiler, not author parse");
            let route = routes.into_iter().next().expect("one route");
            let err = ctx
                .add_route_definition(route)
                .await
                .expect_err("invalid reservation_ttl must fail at route compile")
                .to_string();
            assert!(
                err.contains("reservation_ttl"),
                "error must name the field for {raw:?}, got: {err}"
            );
        }
    }

    #[test]
    fn dsl_default_on_missing_key_is_fail() {
        let yaml = r#"
routes:
  - id: idem-default
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${header.messageId}"
          steps:
            - to: "log:info"
"#;
        let routes = crate::yaml::parse_yaml(yaml).expect("default route must parse");
        let (_, _, on_missing_key, _) = idempotent_step(routes[0].steps(), 0);
        assert_eq!(*on_missing_key, camel_processor::OnMissingKey::Fail);
    }

    #[test]
    fn resolve_remove_on_failure_matrix() {
        assert_eq!(resolve_remove_on_failure(true, None), (true, false));
        assert_eq!(resolve_remove_on_failure(true, Some(true)), (true, false));
        assert_eq!(resolve_remove_on_failure(true, Some(false)), (false, true));
        assert_eq!(resolve_remove_on_failure(false, None), (false, false));
        assert_eq!(resolve_remove_on_failure(false, Some(true)), (true, false));
        assert_eq!(
            resolve_remove_on_failure(false, Some(false)),
            (false, false)
        );
    }

    #[test]
    fn eager_explicit_false_warns_at_compile() {
        let yaml = r#"
routes:
  - id: idem-at-most-once
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${header.messageId}"
          eager: true
          remove_on_failure: false
          steps:
            - to: "log:info"
"#;
        let (result, warns) = capture_warns(|| crate::yaml::parse_yaml(yaml));
        result.expect("explicit at-most-once route must compile");
        assert!(
            warns
                .iter()
                .any(|w| w.contains("idempotent_consumer") && w.contains("at-most-once contract")),
            "expected an at-most-once WARN, got: {warns:?}"
        );
    }

    #[test]
    fn eager_absent_remove_on_failure_compiles_effective_true() {
        let yaml = r#"
routes:
  - id: idem-eager-rollback
    from: "direct:in"
    steps:
      - idempotent_consumer:
          repository: memory
          expression: "${header.messageId}"
          eager: true
          steps:
            - to: "log:info"
"#;
        let routes = crate::yaml::parse_yaml(yaml).expect("eager route must compile");
        let (_, remove_on_failure, _, _) = idempotent_step(routes[0].steps(), 0);
        assert!(
            *remove_on_failure,
            "eager without an explicit flag must default to rollback"
        );
    }

    // WARN capture — mirrors `crates/camel-dsl/src/discovery.rs::capture_warns`
    // and the guard convention in docs/testing/tracing-capture-guards.md.

    struct WarnMessageVisitor<'a>(&'a mut Option<String>);

    impl tracing::field::Visit for WarnMessageVisitor<'_> {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                *self.0 = Some(format!("{value:?}"));
            }
        }
    }

    struct WarnCaptureLayer {
        events: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl<S> tracing_subscriber::Layer<S> for WarnCaptureLayer
    where
        S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
    {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if *event.metadata().level() != tracing::Level::WARN {
                return;
            }
            let mut slot = None;
            event.record(&mut WarnMessageVisitor(&mut slot));
            if let Some(message) = slot {
                self.events
                    .lock()
                    .expect("capture lock")
                    .push(format!("{}: {message}", event.metadata().level()));
            }
        }
    }

    fn capture_warns<T>(body: impl FnOnce() -> T) -> (T, Vec<String>) {
        use tracing_subscriber::prelude::*;
        crate::test_support::ensure_global_tracing_default();
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let guard = tracing_subscriber::registry()
            .with(WarnCaptureLayer {
                events: std::sync::Arc::clone(&events),
            })
            .set_default();
        let out = body();
        drop(guard);
        let captured = events.lock().expect("capture lock").clone();
        (out, captured)
    }

    #[test]
    fn cache_step_repository_defaults_to_none_at_dsl_layer() {
        let step = DeclarativeStep::Cache(CacheStepDef {
            repository: None,
            key: LanguageExpressionDef {
                language: "simple".into(),
                source: "${header.key}".into(),
            },
            ttl: None,
            max_entry_bytes: None,
            coalesce_misses: false,
            on_miss: vec![],
        });
        let canonical = compile_declarative_step_to_canonical(step).unwrap();
        match canonical {
            CanonicalStepSpec::Cache { repository, .. } => {
                assert!(repository.is_none(), "repository should default to None");
            }
            other => panic!("expected Cache, got {other:?}"),
        }
    }

    #[test]
    fn cache_step_compiles_route_to_declarative() {
        use crate::route_ast::{CacheBody, CacheConfig, CacheStep as RouteCacheStep};
        use crate::yaml::ScriptLoadContext;
        use crate::yaml::route_step_to_declarative_step;
        use crate::yaml::{RouteDslStep, StopStep};

        let route_step = RouteDslStep::Cache(RouteCacheStep {
            cache: CacheBody::Full(CacheConfig {
                repository: Some("redis".into()),
                key: "${header.cacheKey}".into(),
                ttl: None,
                max_entry_bytes: None,
                coalesce_misses: None,
                on_miss: vec![RouteDslStep::Stop(StopStep { stop: true })],
            }),
        });

        let decl =
            route_step_to_declarative_step(route_step, &ScriptLoadContext::new(None)).unwrap();
        match decl {
            DeclarativeStep::Cache(def) => {
                assert_eq!(def.repository.as_deref(), Some("redis"));
                assert_eq!(def.key.source, "${header.cacheKey}");
                assert_eq!(def.ttl, None);
                assert_eq!(def.max_entry_bytes, None);
                assert_eq!(def.on_miss.len(), 1);
                assert!(matches!(def.on_miss[0], DeclarativeStep::Stop));
            }
            other => panic!("expected Cache, got {other:?}"),
        }
    }

    #[test]
    fn stream_cache_config_helper_resolves_threshold() {
        // Pins the shared seam both the direct and template materialization
        // paths consume the stream-cache threshold through.
        assert_eq!(stream_cache_config(None, 7).threshold, 7);
        assert_eq!(stream_cache_config(Some(3), 7).threshold, 3);
    }

    #[test]
    fn yaml_expression_only_aggregate_compiles_on_both_paths() {
        let yaml = r#"
routes:
  - id: "aggregate-expression-only"
    from: "direct:start"
    steps:
      - aggregate:
          correlation_key: "${header.orderId}"
          completion_size: 2
"#;
        let routes = crate::yaml::parse_yaml_to_declarative(yaml).expect("yaml must parse");
        assert_eq!(routes.len(), 1);
        let route = routes.into_iter().next().expect("one route");

        let compiled = compile_declarative_route(route.clone()).expect("builder path must compile");
        let agg = compiled
            .steps()
            .iter()
            .find_map(|step| match step {
                BuilderStep::Aggregate { config } => Some(config),
                _ => None,
            })
            .expect("expected an Aggregate step on the builder path");
        assert!(
            matches!(
                agg.correlation,
                CorrelationStrategy::Expression { ref expr, ref language }
                    if expr == "${header.orderId}" && language == "simple"
            ),
            "expected Expression correlation, got: {:?}",
            agg.correlation
        );

        let (spec, loss_report) = compile_declarative_route_to_canonical(route, false)
            .expect("canonical path must compile");
        assert!(loss_report.is_none());
        let canonical = spec
            .steps
            .iter()
            .find_map(|step| match step {
                CanonicalStepSpec::Aggregate(config) => Some(config),
                _ => None,
            })
            .expect("expected an Aggregate step on the canonical path");
        assert_eq!(
            canonical.correlation_key.as_deref(),
            Some("${header.orderId}")
        );
    }

    #[test]
    fn yaml_both_present_expression_overrides_header() {
        let yaml = r#"
routes:
  - id: "aggregate-both-sources"
    from: "direct:start"
    steps:
      - aggregate:
          header: "region"
          correlation_key: "${header.orderId}"
          completion_size: 2
"#;
        let routes = crate::yaml::parse_yaml_to_declarative(yaml).expect("yaml must parse");
        assert_eq!(routes.len(), 1);
        let route = routes.into_iter().next().expect("one route");

        let compiled = compile_declarative_route(route.clone()).expect("builder path must compile");
        let agg = compiled
            .steps()
            .iter()
            .find_map(|step| match step {
                BuilderStep::Aggregate { config } => Some(config),
                _ => None,
            })
            .expect("expected an Aggregate step on the builder path");
        assert!(
            matches!(
                agg.correlation,
                CorrelationStrategy::Expression { ref expr, ref language }
                    if expr == "${header.orderId}" && language == "simple"
            ),
            "correlation_key must override header, got: {:?}",
            agg.correlation
        );

        let (spec, loss_report) = compile_declarative_route_to_canonical(route, false)
            .expect("canonical path must compile");
        assert!(loss_report.is_none());
        let canonical = spec
            .steps
            .iter()
            .find_map(|step| match step {
                CanonicalStepSpec::Aggregate(config) => Some(config),
                _ => None,
            })
            .expect("expected an Aggregate step on the canonical path");
        assert_eq!(
            canonical.correlation_key.as_deref(),
            Some("${header.orderId}")
        );
    }

    #[test]
    fn yaml_missing_both_sources_is_rejected_at_route_level() {
        let yaml = r#"
routes:
  - id: "aggregate-no-source"
    from: "direct:start"
    steps:
      - aggregate:
          header: ""
          completion_size: 2
"#;
        let routes = crate::yaml::parse_yaml_to_declarative(yaml).expect("yaml must parse");
        assert_eq!(routes.len(), 1);
        let route = routes.into_iter().next().expect("one route");

        let Err(err) = compile_declarative_route(route) else {
            panic!("aggregate without header and correlation_key must be rejected");
        };
        assert!(
            err.to_string().contains("correlation source"),
            "error must mention correlation source, got: {err}"
        );
    }

    /// Task 1.3 (transacted-canonical-walk): the declarative lowering entry and
    /// the canonical/core route-add entry must reach the SAME transacted-walk
    /// visitor, so neither path can drift into its own copy of the rules.
    #[test]
    fn declarative_and_canonical_share_one_walk() {
        use camel_api::transaction::TransactionError;

        // Structural half: assert against PRODUCTION text only. The searched
        // strings also live in this test module, so cut the module off first
        // and search only the prefix.
        let src = include_str!("compile.rs");
        let (prod, tests) = src
            .split_once("\n#[cfg(test)]\nmod tests {")
            .expect("test module marker present");
        assert!(
            !tests.is_empty(),
            "the split must leave a non-empty test module behind"
        );
        assert!(
            prod.contains("walk_transacted_block_deferred(&built, resolve_manager)"),
            "declarative lowering must reach the deferred transacted walk"
        );
        // The trailing `(` excludes the `_deferred*` wrappers: only the core
        // route-add site calls the registry-resolving walk. Textual read only —
        // no new dependency on camel-core from the DSL crate.
        assert!(
            include_str!("../../camel-core/src/lifecycle/application/commands.rs")
                .contains("crate::transacted_walk::walk_transacted_block("),
            "canonical route-add must reach the registry-resolving transacted walk"
        );
        assert!(
            prod.contains("walk_transacted_block_deferred_unresolved(&built)"),
            "camel-dsl canonical lowering arm must reach the shared transacted walk"
        );

        // Task 4.1 (sql-managed-join): the SAME route-level Managed scan must
        // be wired on all three entries. Declarative side: the route gate in
        // `transacted_validation.rs` reuses the camel-core predicate and
        // raises the typed rejection.
        assert!(
            include_str!("transacted_validation.rs")
                .contains("camel_core::transacted_walk::is_managed_sql_uri")
                && include_str!("transacted_validation.rs")
                    .contains("TransactionError::ManagedOutsideBlock"),
            "declarative route gate must run the camel-core Managed scan"
        );
        // Canonical side: the lowering entry runs the one outside-block walk.
        assert!(
            prod.contains("walk_managed_steps_outside_blocks(&compiled)"),
            "camel-dsl canonical lowering must run the outside-block Managed scan"
        );
        // Seam: the predicate and the scan are one implementation in camel-core.
        assert!(
            include_str!("../../camel-core/src/transacted_walk.rs")
                .contains("pub fn walk_managed_steps_outside_blocks"),
            "camel-core owns the one outside-block Managed scan"
        );

        // Behavioural half: a dynamic target inside a declarative block is
        // deferred by the S1 AST validator (transacted_validation.rs:316-318),
        // so this rejection can only come from the LOWERED walk — it proves the
        // declarative entry ran it.
        let route = DeclarativeRoute {
            from: "direct:start".into(),
            route_id: "share-walk".into(),
            auto_startup: true,
            startup_order: 0,
            concurrency: None,
            error_handler: None,
            circuit_breaker: None,
            security_policy: None,
            unit_of_work: None,
            steps: vec![DeclarativeStep::Transacted(TransactedStepDef {
                datasource: "pg".into(),
                steps: vec![
                    DeclarativeStep::To(ToStepDef::new("sql:select 1?datasource=pg")),
                    DeclarativeStep::RecipientList(RecipientListStepDef {
                        expression: make_predicate("${body}"),
                        delimiter: ",".into(),
                        parallel: false,
                        parallel_limit: None,
                        stop_on_exception: false,
                        aggregation: MulticastAggregationDef::LastWins,
                    }),
                ],
            })],
            http_error_mapping: None,
            trace_attributes: None,
        };
        let Err(CamelError::Transaction(TransactionError::DynamicTargetUnprovable { step })) =
            compile_declarative_route(route)
        else {
            panic!("declarative lowering must reject the dynamic recipient-list target");
        };
        assert_eq!(step, "recipient-list");

        // Direct-walk half: the canonical entry walks the very same lowered
        // shape and must produce the identical typed rejection.
        let built = BuilderStep::Transacted {
            datasource: "pg".into(),
            steps: vec![
                BuilderStep::To("sql:select 1?datasource=pg".into()),
                BuilderStep::DeclarativeRecipientList {
                    expression: make_predicate("${body}"),
                    delimiter: ",".into(),
                    parallel: false,
                    parallel_limit: None,
                    stop_on_exception: false,
                    aggregation: "last_wins".into(),
                },
            ],
        };
        let Err(CamelError::Transaction(TransactionError::DynamicTargetUnprovable { step })) =
            camel_core::transacted_walk::walk_transacted_block(
                &built,
                &|_ds: &str| None,
                &|_ds: &str| None,
            )
        else {
            panic!("canonical walk must reject the dynamic recipient-list target");
        };
        assert_eq!(step, "recipient-list");
    }

    // ── host-capability-contracts 3b.4: DSL extension declarations ──

    /// `direct` ingress only, no host capability: the profile every
    /// declaration fixture is judged against. The consumer scheme is listed
    /// so a rejection names the extension declaration, never the bare
    /// restricted profile's empty scheme list.
    fn restricted_direct_host() -> camel_core::HostProfile {
        camel_core::HostProfile::restricted("test-host")
            .with_consumer_schemes(["direct"])
            .with_component_schemes(["log"])
            .into()
    }

    fn admit_on(
        definition: &camel_core::RouteDefinition,
        profile: &camel_core::HostProfile,
    ) -> Result<(), camel_api::HostCapabilityError> {
        camel_core::host_profile::validate_route_capabilities(
            definition,
            profile,
            &camel_core::NoExtensions,
        )
    }

    fn parse_roles_route(yaml: &str, ctx: SecurityCompileContext) -> camel_core::RouteDefinition {
        let mut definitions = crate::yaml::parse_yaml_with_threshold_and_security(
            yaml,
            camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD,
            ctx,
        )
        .expect("the roles-policy fixture parses");
        assert_eq!(definitions.len(), 1, "the fixture declares one route");
        definitions.remove(0)
    }

    /// A built-in roles policy is a pure matcher: with the host declaring its
    /// authenticator to need nothing, the route's extension declaration is
    /// `none` and host admission passes.
    #[test]
    fn dsl_builtin_security_policy_declares_nothing() {
        use camel_api::HostRequirements;

        const YAML: &str = r#"
routes:
  - id: roles-policy
    from: direct://in
    security_policy:
      roles: ["admin"]
    steps:
      - to: log:info
"#;
        let ctx = SecurityCompileContext::new(Some(test_authenticator("admin")), None)
            .with_authenticator_requirements(HostRequirements::none());
        let definition = parse_roles_route(YAML, ctx);
        assert!(
            definition.security_policy_config().is_some(),
            "the roles policy must lower onto the route"
        );
        assert!(
            definition.security_authenticator().is_some(),
            "the roles policy must attach its authenticator"
        );

        admit_on(&definition, &restricted_direct_host()).expect(
            "a built-in roles policy over an authenticator declared to need nothing passes \
             host admission",
        );
    }

    /// A registry-resolved policy is code the DSL cannot see into; its
    /// declaration stays unknown and the restricted host rejects it as
    /// unclassified.
    #[test]
    fn registry_resolved_security_policy_stays_unknown() {
        use camel_api::HostRequirement;

        const YAML: &str = r#"
routes:
  - id: ref-policy
    from: direct://in
    security_policy:
      ref: "custom"
    steps:
      - to: log:info
"#;
        let registry = std::sync::Arc::new(camel_auth::SecurityPolicyRegistry::new());
        registry.register("custom", std::sync::Arc::new(TestPolicy));
        let ctx = SecurityCompileContext::new(None, Some(registry));
        let definition = parse_roles_route(YAML, ctx);

        let error = admit_on(&definition, &restricted_direct_host())
            .expect_err("a ref policy is registry-resolved and never classified by the DSL");
        assert_eq!(error.violations.len(), 1, "{error}");
        let violation = &error.violations[0];
        assert_eq!(violation.location, "extensions.extension_points");
        assert!(
            matches!(violation.requirement, HostRequirement::Unclassified(_)),
            "the registry-resolved policy stays unclassified: {error}"
        );
    }

    /// The authenticator's declared needs reach the host check through the
    /// route's extension declaration.
    #[test]
    fn authenticator_requirements_reach_the_check() {
        use camel_api::{HostCapability, HostRequirement, HostRequirements, Unavailability};

        const YAML: &str = r#"
routes:
  - id: blocking-authenticator
    from: direct://in
    security_policy:
      scopes: ["read:api"]
    steps:
      - to: log:info
"#;
        let ctx = SecurityCompileContext::new(Some(test_authenticator("reader")), None)
            .with_authenticator_requirements(HostRequirements::of([
                HostCapability::BlockingExecution,
            ]));
        let definition = parse_roles_route(YAML, ctx);

        let error = admit_on(&definition, &restricted_direct_host())
            .expect_err("the profile does not provide BlockingExecution");
        assert_eq!(error.violations.len(), 1, "{error}");
        let violation = &error.violations[0];
        assert_eq!(violation.location, "extensions.extension_points");
        assert_eq!(
            violation.requirement,
            HostRequirement::Capability(HostCapability::BlockingExecution),
            "the authenticator declaration must reach the checker: {error}"
        );
        assert_eq!(violation.kind, Unavailability::NotConfigured);
        assert!(
            violation.needed_for.contains("security"),
            "the violation is located at the security extension point: {error}"
        );
    }

    /// A policy and its authenticator contribute to ONE union: the declared
    /// requirements are checked as one set, and dropping either side of the
    /// lowering leaves the declaration following the lowered artifacts.
    #[test]
    fn policy_and_authenticator_requirements_union() {
        use camel_api::{HostCapability, HostRequirement, HostRequirements};

        const YAML: &str = r#"
routes:
  - id: union
    from: direct://in
    security_policy:
      roles: ["admin"]
    steps:
      - to: log:info
"#;
        let ctx = SecurityCompileContext::new(Some(test_authenticator("admin")), None)
            .with_authenticator_requirements(HostRequirements::of([
                HostCapability::BlockingExecution,
                HostCapability::AsyncSleep,
            ]));

        // One union, two needs: the declared location appears once and names
        // both capabilities when both are missing.
        let definition = parse_roles_route(YAML, ctx.clone());
        let error = admit_on(&definition, &restricted_direct_host())
            .expect_err("the profile provides neither declared capability");
        assert_eq!(error.violations.len(), 2, "{error}");
        assert!(
            error.violations.iter().all(|violation| {
                violation.location == "extensions.extension_points"
                    && matches!(violation.requirement, HostRequirement::Capability(_))
            }),
            "both needs come from the one extension declaration: {error}"
        );
        let named: Vec<HostCapability> = error
            .violations
            .iter()
            .filter_map(|violation| match violation.requirement {
                HostRequirement::Capability(capability) => Some(capability),
                _ => None,
            })
            .collect();
        assert!(
            named.contains(&HostCapability::BlockingExecution)
                && named.contains(&HostCapability::AsyncSleep),
            "the union covers both declared needs: {error}"
        );

        // Removing the policy setter: the same context over a route without a
        // security policy contributes nothing; the authenticator declaration
        // is not applied to a route that never uses it.
        const NO_POLICY: &str = r#"
routes:
  - id: no-policy
    from: direct://in
    steps:
      - to: log:info
"#;
        let no_policy = parse_roles_route(NO_POLICY, ctx);
        admit_on(&no_policy, &restricted_direct_host())
            .expect("without a policy, the authenticator declaration is not a route need");

        // Removing the authenticator-requirements setter: the default is
        // unknown, so the union is unclassified rather than silently pure.
        let default_ctx = SecurityCompileContext::new(Some(test_authenticator("admin")), None);
        let undeclared = parse_roles_route(YAML, default_ctx);
        let error = admit_on(&undeclared, &restricted_direct_host())
            .expect_err("an authenticator nobody classified is rejected");
        assert_eq!(error.violations.len(), 1, "{error}");
        assert_eq!(error.violations[0].location, "extensions.extension_points");
        assert!(
            matches!(
                error.violations[0].requirement,
                HostRequirement::Unclassified(_)
            ),
            "the default declaration is unknown, not pure: {error}"
        );
    }

    /// An inline `on_steps` pipeline is composed into an opaque processor the
    /// route walker cannot see. Its claim is computed before composition: a
    /// classified lowering contributes its declaration, an opaque one stays
    /// unknown (never silently vouched pure).
    #[test]
    fn opaque_on_steps_is_never_vouched_pure() {
        use camel_api::HostRequirement;

        const OPAQUE: &str = r#"
routes:
  - id: opaque-on-steps
    from: direct://in
    error_handler:
      on_exceptions:
        - kind: "*"
          steps:
            - marshal: json
    steps:
      - to: log:info
"#;
        let definition = crate::yaml::parse_yaml(OPAQUE)
            .expect("the opaque on_steps fixture parses")
            .remove(0);
        let error = admit_on(&definition, &restricted_direct_host())
            .expect_err("an opaque on_steps composition stays unknown");
        assert_eq!(error.violations.len(), 1, "{error}");
        assert_eq!(error.violations[0].location, "extensions.extension_points");
        assert!(
            matches!(
                error.violations[0].requirement,
                HostRequirement::Unclassified(_)
            ),
            "the opaque composition must not be vouched pure: {error}"
        );

        // The discriminating other half: a classified lowering in `on_steps`
        // is vacuous, so the declaration is `none` and the route is admitted.
        const CLASSIFIED: &str = r#"
routes:
  - id: classified-on-steps
    from: direct://in
    error_handler:
      on_exceptions:
        - kind: "*"
          steps:
            - log: "handled inline"
    steps:
      - to: log:info
"#;
        let definition = crate::yaml::parse_yaml(CLASSIFIED)
            .expect("the classified on_steps fixture parses")
            .remove(0);
        admit_on(&definition, &restricted_direct_host())
            .expect("a pure classified on_steps lowering declares needing nothing");
    }

    // --- destination-template guard (document level) ---

    /// Minimal route document whose `steps:` body is the supplied
    /// pre-indented YAML lines.
    fn destination_doc(steps: &str) -> String {
        format!("routes:\n  - id: destination-guard\n    from: \"direct:in\"\n    steps:\n{steps}")
    }

    /// Route document with a single `to:` step.
    fn destination_to_doc(uri: &str) -> String {
        destination_doc(&format!("      - to: \"{uri}\"\n"))
    }

    /// Route document whose `error_handler:` body is the supplied
    /// pre-indented YAML lines (6 spaces, same shape as
    /// `yaml.rs::test_parse_yaml_to_declarative_parses_on_exceptions`).
    fn destination_error_handler_doc(error_handler_yaml: &str) -> String {
        format!(
            "routes:\n  - id: destination-guard-eh\n    from: \"direct:in\"\n    error_handler:\n{error_handler_yaml}"
        )
    }

    /// Loads `doc` and returns the rendered rejection.
    fn load_rejection(doc: &str) -> String {
        match crate::yaml::parse_yaml(doc) {
            Ok(_) => panic!("the document must be rejected, but it loaded: {doc}"),
            Err(err) => err.to_string(),
        }
    }

    fn assert_message_contains(message: &str, expected: &[&str]) {
        for expected in expected {
            assert!(
                message.contains(expected),
                "message {message:?} must contain {expected:?}"
            );
        }
    }

    #[test]
    fn load_rejects_header_token_in_to_location() {
        for (uri, token) in [
            ("http://pbx/x/${header.id}", "${header.id}"),
            ("http://pbx/x/${ header.id }", "${ header.id }"),
            ("http://pbx/x/${header.id", "${header.id"),
        ] {
            let message = load_rejection(&destination_to_doc(uri));
            assert_message_contains(
                &message,
                &[
                    token,
                    "namespace 'header'",
                    "routing_slip",
                    "recipient_list",
                ],
            );
            assert!(
                !message.contains("URI '"),
                "message {message:?} must omit the URI field"
            );
        }
    }

    #[test]
    fn load_rejects_body_and_exchange_property_and_exception_in_to() {
        for (uri, class, token) in [
            ("seda:x/${body}", "namespace 'body'", "${body}"),
            (
                "kafka:orders/${exchangeProperty.key}",
                "namespace 'exchangeProperty'",
                "${exchangeProperty.key}",
            ),
            (
                "kafka:dlq/${exception.message}",
                "namespace 'exception'",
                "${exception.message}",
            ),
        ] {
            let message = load_rejection(&destination_to_doc(uri));
            assert_message_contains(&message, &[class, token, "routing_slip", "recipient_list"]);
        }
    }

    #[test]
    fn load_rejects_property_alias_with_exchange_property_class() {
        let uri = "kafka:orders/${property.key}";
        let message = load_rejection(&destination_to_doc(uri));
        assert_message_contains(
            &message,
            &["${property.key}", "namespace 'exchangeProperty'"],
        );
    }

    #[test]
    fn load_rejects_mustache_token_in_to() {
        let uri = "http://pbx/x/{{id}}";
        let message = load_rejection(&destination_to_doc(uri));
        assert_message_contains(
            &message,
            &[
                "{{id}}",
                "mustache placeholder",
                "routing_slip",
                "recipient_list",
            ],
        );
    }

    /// The rejection omits the URI field: `redact_url` cannot prove the URI
    /// bytes safe, so the credential riding inside the token or its authority
    /// window must never reach the message. Five fixtures, one per leak shape,
    /// all through the document loader. RED evidence for these fixtures is the
    /// shared builder's own recorded failure (same fixtures, same builder).
    #[test]
    fn load_rejects_credential_uris_without_uri_field() {
        // (fixture, forbidden live credential, expected class lines)
        let fixtures: [(&str, &str, &[&str]); 5] = [
            (
                "https://user:secret-sentinel{{tenant?x}}@host/x",
                "secret-sentinel",
                &["mustache placeholder"],
            ),
            (
                "https://user:${header.secret-sentinel?x}@host/x",
                "secret-sentinel",
                &["namespace 'header'", "[redacted]"],
            ),
            (
                "https://name@outer/a//user:${header.secret-sentinel?x}@host/x",
                "secret-sentinel",
                &["namespace 'header'", "[redacted]"],
            ),
            (
                "https://user:secret{{a/b}}@host/x",
                "user:secret",
                &["mustache placeholder", "[redacted]"],
            ),
            (
                "kafka:orders?brokers=127.0.0.1:9092&password=hunter2&topic={{topic}}",
                "hunter2",
                &["mustache placeholder"],
            ),
        ];
        for (uri, forbidden_credential, expected) in fixtures {
            let message = load_rejection(&destination_to_doc(uri));
            assert_message_contains(
                &message,
                &[
                    expected,
                    &[
                        "runtime template token '[redacted]'",
                        "routing_slip",
                        "recipient_list",
                    ],
                ]
                .concat(),
            );
            for forbidden in [forbidden_credential, "URI '"] {
                assert!(
                    !message.contains(forbidden),
                    "message {message:?} for {uri:?} must not contain {forbidden:?}"
                );
            }
        }
    }

    #[test]
    fn load_accepts_env_namespace_via_injected_lookup() {
        let doc = destination_to_doc("http://host:${env:PORT}/x");
        let routes = crate::yaml::parse_routes_with_env(&doc, &|name| {
            (name == "PORT").then(|| "8080".to_string())
        })
        .expect("a resolved load-time token leaves no runtime token in the location");
        assert_eq!(routes.len(), 1);
    }

    #[test]
    fn load_accepts_arg_namespace_via_job_path_seam() {
        let doc = destination_to_doc("seda:x/${arg:NAME}");
        let interpolated =
            crate::env_interpolation::interpolate_with_args(&doc, &|_| None, &|name| {
                (name == "NAME").then(|| "42".to_string())
            })
            .expect("the job-path seam resolves the argument token");
        crate::yaml::parse_yaml(&interpolated)
            .expect("a resolved argument token leaves no runtime token in the location");
    }

    #[test]
    fn load_accepts_escaped_load_time_namespaces() {
        let doc = destination_to_doc("seda:x/$${env:VAR}/$${arg:NAME}");
        let routes = crate::yaml::parse_routes_with_env(&doc, &|_| None)
            .expect("escaped load-time namespaces become literal text");
        let uri = routes[0]
            .steps()
            .iter()
            .find_map(|step| match step {
                BuilderStep::To(uri) => Some(uri.as_str()),
                _ => None,
            })
            .expect("the compiled route carries the `to` step");
        assert_eq!(
            uri, "seda:x/${env:VAR}/${arg:NAME}",
            "the escapes must stay literal load-time-namespace text"
        );
    }

    #[test]
    fn escaped_runtime_token_still_rejected() {
        // `$${header.x}` interpolates to the literal `${header.x}` — the
        // escape preserves the runtime token, and the guard rejects it.
        let interpolated =
            crate::env_interpolation::interpolate_env_with("seda:x/$${header.x}", &|_| None)
                .expect("the escape form resolves without a lookup hit");
        assert!(interpolated.contains("${header.x}"));
        match camel_core::destination_template::runtime_template_token(&interpolated) {
            Some(camel_core::destination_template::TemplateToken::Namespace { token, class }) => {
                assert_eq!(class, "header");
                assert_eq!(token, "${header.x}");
            }
            other => panic!("expected a namespace token, got {other:?}"),
        }
    }

    #[test]
    fn load_accepts_plain_uri_with_dollar_and_brace() {
        for uri in ["direct:a$b{c}", "seda:{single}"] {
            crate::yaml::parse_yaml(&destination_to_doc(uri))
                .unwrap_or_else(|err| panic!("plain URI {uri} must load, got: {err}"));
        }
    }

    #[test]
    fn load_accepts_query_value_token() {
        crate::yaml::parse_yaml(&destination_to_doc(
            "file:/tmp/out?fileName=${header.id}.txt",
        ))
        .expect("a query-parameter token belongs to the component, not the location guard");
    }

    #[test]
    fn load_accepts_routing_slip_and_recipient_list_templates() {
        let slip = destination_doc(
            "      - routing_slip:\n          simple: \"http://pbx/api/calls/${header.callId}\"\n",
        );
        crate::yaml::parse_yaml(&slip).expect("routing_slip computes its destination per exchange");

        let recipient_list = destination_doc(
            "      - recipient_list:\n          simple: \"seda:${header.queue}\"\n",
        );
        crate::yaml::parse_yaml(&recipient_list)
            .expect("recipient_list computes its destinations per exchange");
    }

    #[test]
    fn load_rejects_templated_wire_tap_enrich_poll_enrich() {
        let uri = "seda:x/${header.id}";
        let shared = [
            "${header.id}",
            "namespace 'header'",
            "routing_slip",
            "recipient_list",
        ];

        let wire_tap = load_rejection(&destination_doc(&format!("      - wire_tap: \"{uri}\"\n")));
        assert_message_contains(
            &wire_tap,
            &[
                &shared[..],
                &["step 'wire_tap'", "a wire tap is a side send"],
            ]
            .concat(),
        );

        let enrich = load_rejection(&destination_doc(&format!(
            "      - enrich:\n          uri: \"{uri}\"\n"
        )));
        assert_message_contains(
            &enrich,
            &[
                &shared[..],
                &["step 'enrich'", "enrichment merges the reply"],
            ]
            .concat(),
        );

        let poll_enrich = load_rejection(&destination_doc(&format!(
            "      - poll_enrich:\n          uri: \"{uri}\"\n"
        )));
        assert_message_contains(
            &poll_enrich,
            &[
                &shared[..],
                &["step 'poll_enrich'", "enrichment merges the reply"],
            ]
            .concat(),
        );
    }

    #[test]
    fn load_rejects_nested_on_miss_and_breaker_fallback() {
        let on_miss = destination_doc(
            "      - cache:\n          key: \"${header.cacheKey}\"\n          on_miss:\n            - to: \"seda:x/${header.id}\"\n",
        );
        assert_message_contains(
            &load_rejection(&on_miss),
            &[
                "${header.id}",
                "namespace 'header'",
                "routing_slip",
                "recipient_list",
            ],
        );

        let breaker_fallback = "\
routes:
  - id: destination-guard-cb
    from: \"direct:in\"
    circuit_breaker:
      failure_threshold: 1
      open_duration_ms: 1000
      fallback:
        - to: \"seda:x/${header.id}\"
    steps:
      - to: \"log:info\"
";
        assert_message_contains(
            &load_rejection(breaker_fallback),
            &[
                "${header.id}",
                "namespace 'header'",
                "routing_slip",
                "recipient_list",
            ],
        );
    }

    /// Loads a canonical JSON document and returns the rendered rejection.
    fn canonical_rejection(json: &str) -> String {
        match crate::canonical::parse_canonical_json(json) {
            Ok(_) => panic!("the canonical document must be rejected, but it loaded: {json}"),
            Err(err) => err.to_string(),
        }
    }

    #[test]
    fn canonical_rejects_templated_to_and_wire_tap() {
        let to_json = r#"{"routes":[{"route_id":"r","from":"timer:tick?period=1000","steps":[{"step":"to","config":{"uri":"seda:x/${header.id}"}}],"version":1}]}"#;
        assert_message_contains(
            &canonical_rejection(to_json),
            &[
                "${header.id}",
                "namespace 'header'",
                "routing_slip",
                "recipient_list",
            ],
        );

        let wire_tap_json = r#"{"routes":[{"route_id":"r","from":"timer:tick?period=1000","steps":[{"step":"wire_tap","config":{"uri":"seda:x/${body}"}}],"version":1}]}"#;
        assert_message_contains(
            &canonical_rejection(wire_tap_json),
            &[
                "${body}",
                "namespace 'body'",
                "routing_slip",
                "recipient_list",
                "a wire tap is a side send",
            ],
        );
    }

    #[test]
    fn materialized_template_params_stay_legal() {
        let template = camel_api::template::RouteTemplateSpec {
            id: "destination-guard-template".into(),
            parameters: vec![camel_api::template::TemplateParameterSpec {
                name: "topic".into(),
                default_value: None,
                description: None,
                parameter_type: camel_api::template::TemplateParamType::String,
            }],
            routes: vec![serde_json::json!({
                "id": "destination-guard-materialized",
                "from": "direct:in",
                "steps": [{ "to": "kafka:{{topic}}" }]
            })],
        };
        let templated = camel_api::template::TemplatedRouteSpec {
            route_template_ref: "destination-guard-template".into(),
            route_id: None,
            parameters: [("topic".to_string(), "orders".to_string())]
                .into_iter()
                .collect(),
        };

        let compiled = crate::template::materializer::materialize_and_compile(
            &template,
            &templated,
            camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD,
            SecurityCompileContext::default(),
        )
        .expect("template substitution runs before the destination guard");

        assert_eq!(compiled.len(), 1);
    }

    // --- destination-template guard (error-handler document surfaces) ---
    //
    // RED baseline: `dead_letter_channel` and `handled_by` are resolved
    // without any destination guard, so a templated URI loads silently.

    #[test]
    fn error_handler_document_rejects_templated_dead_letter_channel() {
        let doc = destination_error_handler_doc(
            "      dead_letter_channel: \"kafka:dlq/${header.id}\"\n",
        );
        assert_message_contains(
            &load_rejection(&doc),
            &[
                "step 'dead_letter_channel'",
                "${header.id}",
                "namespace 'header'",
                "routing_slip",
                "recipient_list",
            ],
        );
    }

    #[test]
    fn error_handler_document_accepts_clean_dead_letter_channel() {
        let doc = destination_error_handler_doc("      dead_letter_channel: \"log:clean-dlc\"\n");
        crate::yaml::parse_yaml(&doc).expect("a clean dead_letter_channel must load");
    }

    #[test]
    fn error_handler_document_rejects_templated_handled_by() {
        let doc = destination_error_handler_doc(
            "      on_exceptions:\n        - kind: \"Io\"\n          handled_by: \"seda:x/${exception.message}\"\n",
        );
        assert_message_contains(
            &load_rejection(&doc),
            &[
                "step 'handled_by'",
                "${exception.message}",
                "namespace 'exception'",
                "routing_slip",
                "recipient_list",
            ],
        );
    }

    #[test]
    fn error_handler_document_accepts_clean_handled_by() {
        let doc = destination_error_handler_doc(
            "      on_exceptions:\n        - kind: \"Io\"\n          handled_by: \"mock:clean-handled\"\n",
        );
        crate::yaml::parse_yaml(&doc).expect("a clean handled_by must load");
    }

    /// Anti-false-positive pin: a templated `from:` URI is not a static
    /// destination, so this guard must leave it legal.
    #[test]
    fn templated_from_uri_stays_legal() {
        let doc = "\
routes:
  - id: destination-guard-from
    from: \"direct:${header.id}\"
    steps:
      - to: \"log:info\"
";
        crate::yaml::parse_yaml(doc).expect("a templated from URI is not a static destination");
    }

    /// Anti-false-positive pin: language delegates (`jsonpath`, …) are legal
    /// `${…}` namespaces, not runtime lookups.
    #[test]
    fn destination_jsonpath_delegate_stays_legal() {
        crate::yaml::parse_yaml(&destination_to_doc("seda:x/${jsonpath:$.a}"))
            .expect("a language delegate destination must load");
    }
}
