//! Admission of idempotent consumer routes against host profiles: the lazy
//! path needs only what its bound repository entry declares, the eager path
//! adds the processor's own monotonic-clock need, and unclassified code is
//! waived only by `accepting_unclassified`.
//!
//! Every test runs through `CamelContext::add_route_definition` after
//! registering the repository entries on the built context. Profiles are
//! local to this integration-test crate; the `RecordingRepo` double stands in
//! for repositories that need a live server (the Redis entry's admission is
//! read from its declaration).

use std::sync::Arc;

use async_trait::async_trait;
use camel_api::{
    CamelError, ClaimOutcome, CommitOutcome, HostCapability, HostRequirement, HostRequirements,
    IdempotentRepository, LanguageExpressionDef, ReleaseOutcome, ReservationToken, TakeOverOutcome,
};
use camel_core::{
    BuilderStep, CamelContext, HostProfile, JournalDurability, RedbIdempotentRepository,
    RouteControllerHandle, RouteDefinition, RuntimeExecutionAdapter,
};

fn restricted_shared_state() -> HostProfile {
    HostProfile::restricted("shared-state")
        .with_consumer_schemes(["direct"])
        .provides(HostCapability::SharedState)
        .into()
}

fn restricted_providing(capabilities: &[HostCapability]) -> HostProfile {
    let mut profile = HostProfile::restricted("shared-state").with_consumer_schemes(["direct"]);
    for capability in capabilities {
        profile = profile.provides(*capability);
    }
    profile.into()
}

fn accepting_unclassified_shared_state() -> HostProfile {
    HostProfile::restricted("shared-state")
        .with_consumer_schemes(["direct"])
        .provides(HostCapability::SharedState)
        .accepting_unclassified()
        .into()
}

fn profile_providing_all_but(unprovided: &[HostCapability]) -> HostProfile {
    let mut profile = HostProfile::restricted("all-but-wall").with_consumer_schemes(["direct"]);
    for capability in HostCapability::ALL {
        if !unprovided.contains(capability) {
            profile = profile.provides(*capability);
        }
    }
    profile.into()
}

fn idem_route_for(repository: &str, eager: bool) -> RouteDefinition {
    RouteDefinition::new(
        "direct:in",
        vec![BuilderStep::IdempotentConsumer {
            repository: repository.to_string(),
            expression: LanguageExpressionDef {
                language: "simple".to_string(),
                source: "${header.id}".to_string(),
            },
            steps: vec![],
            eager,
            remove_on_failure: false,
            on_missing_key: camel_processor::OnMissingKey::Fail,
            namespace: None,
            reservation_ttl: Some("30s".to_string()),
        }],
    )
    .with_route_id("idem-route")
}

fn eager_idem_route() -> RouteDefinition {
    idem_route_for("memory", true)
}

fn lazy_idem_route() -> RouteDefinition {
    idem_route_for("memory", false)
}

async fn build_profiled(profile: HostProfile) -> (CamelContext, RouteControllerHandle) {
    let captured: Arc<std::sync::Mutex<Option<RouteControllerHandle>>> =
        Arc::new(std::sync::Mutex::new(None));
    let capture = Arc::clone(&captured);
    let ctx = CamelContext::builder()
        .host_profile(profile)
        .with_execution_factory(move |controller| {
            *capture.lock().expect("capture the controller handle") = Some(controller.clone());
            Arc::new(RuntimeExecutionAdapter::new(controller))
        })
        .build()
        .await
        .expect("build the profiled context");
    let handle = captured
        .lock()
        .expect("read the captured controller handle")
        .take()
        .expect("the execution factory runs during build");
    (ctx, handle)
}

#[derive(Debug)]
struct RecordingRepo {
    name: String,
}

impl RecordingRepo {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
        }
    }
}

#[async_trait]
impl IdempotentRepository for RecordingRepo {
    fn name(&self) -> &str {
        &self.name
    }

    async fn contains(&self, _key: &str) -> Result<bool, CamelError> {
        Ok(false)
    }

    async fn add(&self, _key: &str) -> Result<bool, CamelError> {
        Ok(true)
    }

    async fn remove(&self, _key: &str) -> Result<(), CamelError> {
        Ok(())
    }

    async fn clear(&self) -> Result<(), CamelError> {
        Ok(())
    }

    async fn claim(
        &self,
        _key: &str,
        _token: &ReservationToken,
        _ttl: std::time::Duration,
    ) -> Result<ClaimOutcome, CamelError> {
        Ok(ClaimOutcome::Claimed)
    }

    async fn take_over(
        &self,
        _key: &str,
        _old_token: &ReservationToken,
        _new_token: &ReservationToken,
        _ttl: std::time::Duration,
    ) -> Result<TakeOverOutcome, CamelError> {
        Ok(TakeOverOutcome::Absent)
    }

    async fn commit(
        &self,
        _key: &str,
        _token: &ReservationToken,
    ) -> Result<CommitOutcome, CamelError> {
        Ok(CommitOutcome::LostLease)
    }

    async fn release(
        &self,
        _key: &str,
        _token: &ReservationToken,
    ) -> Result<ReleaseOutcome, CamelError> {
        Ok(ReleaseOutcome::NotHeld)
    }
}

async fn register_redb(ctx: &mut CamelContext, path: std::path::PathBuf) {
    let repo = RedbIdempotentRepository::new("redb", path, JournalDurability::Immediate)
        .await
        .expect("open redb idempotent repository");
    ctx.register_idempotent_repository_classified(
        "redb",
        Arc::new(repo),
        HostRequirements::of([HostCapability::WallClock, HostCapability::SharedState]),
    )
    .expect("register classified redb repository");
}

#[tokio::test]
async fn native_profile_admits_eager_idempotent_route() {
    let (ctx, _handle) = build_profiled(HostProfile::native()).await;

    ctx.add_route_definition(eager_idem_route())
        .await
        .expect("native profile admits an eager idempotent route");
}

#[tokio::test]
async fn eager_memory_route_on_all_but_wall_profile_admits() {
    let profile = profile_providing_all_but(&[HostCapability::WallClock]);
    let (ctx, _handle) = build_profiled(profile).await;

    ctx.add_route_definition(eager_idem_route())
        .await
        .expect("eager memory route claims only MonotonicClock and SharedState");
}

#[tokio::test]
async fn lazy_memory_route_rejected_without_monotonic_clock() {
    let (ctx, _handle) = build_profiled(restricted_shared_state()).await;

    let error = ctx
        .add_route_definition(lazy_idem_route())
        .await
        .expect_err("the memory entry declares MonotonicClock + SharedState");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert_eq!(error.profile, "shared-state", "{error}");
    assert!(
        error.violations.iter().any(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::MonotonicClock)
                && violation.location == "steps[0].idempotent_consumer"
        }),
        "expected a MonotonicClock violation from the memory entry: {error}"
    );
}

#[tokio::test]
async fn lazy_redb_route_rejects_without_wall_clock_and_admits_without_monotonic_clock() {
    let dir = tempfile::tempdir().expect("tempdir");

    let (mut rejecting, _handle) = build_profiled(restricted_providing(&[
        HostCapability::SharedState,
        HostCapability::MonotonicClock,
    ]))
    .await;
    register_redb(&mut rejecting, dir.path().join("rejecting.redb")).await;
    let error = rejecting
        .add_route_definition(idem_route_for("redb", false))
        .await
        .expect_err("the redb entry declares WallClock + SharedState");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert_eq!(error.profile, "shared-state", "{error}");
    assert!(
        error.violations.iter().any(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::WallClock)
                && violation.location == "steps[0].idempotent_consumer"
        }),
        "expected a WallClock violation from the redb entry: {error}"
    );

    let (mut admitting, _handle) = build_profiled(restricted_providing(&[
        HostCapability::SharedState,
        HostCapability::WallClock,
    ]))
    .await;
    register_redb(&mut admitting, dir.path().join("admitting.redb")).await;
    admitting
        .add_route_definition(idem_route_for("redb", false))
        .await
        .expect("lazy redb route claims WallClock + SharedState only");
}

#[tokio::test]
async fn lazy_redis_declared_route_admits_without_any_clock() {
    let (mut ctx, _handle) = build_profiled(restricted_shared_state()).await;
    ctx.register_idempotent_repository_classified(
        "redis",
        Arc::new(RecordingRepo::new("redis")),
        HostRequirements::of([HostCapability::SharedState]),
    )
    .expect("register classified redis-declared repository");

    ctx.add_route_definition(idem_route_for("redis", false))
        .await
        .expect("the redis entry needs no host clock");
}

#[tokio::test]
async fn eager_redis_declared_route_still_rejects_without_monotonic_clock() {
    let (mut ctx, _handle) = build_profiled(restricted_shared_state()).await;
    ctx.register_idempotent_repository_classified(
        "redis",
        Arc::new(RecordingRepo::new("redis")),
        HostRequirements::of([HostCapability::SharedState]),
    )
    .expect("register classified redis-declared repository");

    let error = ctx
        .add_route_definition(idem_route_for("redis", true))
        .await
        .expect_err("the eager step's abandoned-token registry needs the monotonic clock");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert_eq!(error.profile, "shared-state", "{error}");
    assert!(
        error.violations.iter().any(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::MonotonicClock)
                && violation.location == "steps[0].idempotent_consumer"
                && violation.needed_for == "abandoned-token takeover deadlines"
        }),
        "expected the eager step-level MonotonicClock violation: {error}"
    );
}

#[tokio::test]
async fn accepting_unclassified_waives_the_repository_unknown_but_not_the_eager_clock() {
    let (mut eager_ctx, _handle) = build_profiled(accepting_unclassified_shared_state()).await;
    eager_ctx
        .register_idempotent_repository("plain", Arc::new(RecordingRepo::new("plain")))
        .expect("plain registration must succeed");
    let error = eager_ctx
        .add_route_definition(idem_route_for("plain", true))
        .await
        .expect_err("accepting unclassified never waives a known unmet capability");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    assert!(
        error.violations.iter().any(|violation| {
            violation.requirement == HostRequirement::Capability(HostCapability::MonotonicClock)
                && violation.location == "steps[0].idempotent_consumer"
                && violation.needed_for == "abandoned-token takeover deadlines"
        }),
        "expected the eager step-level MonotonicClock violation: {error}"
    );

    let (mut lazy_ctx, _handle) = build_profiled(accepting_unclassified_shared_state()).await;
    lazy_ctx
        .register_idempotent_repository("plain", Arc::new(RecordingRepo::new("plain")))
        .expect("plain registration must succeed");
    lazy_ctx
        .add_route_definition(idem_route_for("plain", false))
        .await
        .expect("accepting_unclassified waives the plain repository's Unknown declaration");
}

#[tokio::test]
async fn same_name_classified_admits_undeclared_rejects() {
    let profile =
        restricted_providing(&[HostCapability::SharedState, HostCapability::MonotonicClock]);

    let (mut classified, _handle) = build_profiled(profile.clone()).await;
    classified
        .register_idempotent_repository_classified(
            "store",
            Arc::new(RecordingRepo::new("store")),
            HostRequirements::of([HostCapability::MonotonicClock, HostCapability::SharedState]),
        )
        .expect("classified registration must succeed");
    classified
        .add_route_definition(idem_route_for("store", false))
        .await
        .expect("the classified entry's declaration satisfies the lazy route");

    let (mut plain, _handle) = build_profiled(profile).await;
    plain
        .register_idempotent_repository("store", Arc::new(RecordingRepo::new("store")))
        .expect("plain registration must succeed");
    let error = plain
        .add_route_definition(idem_route_for("store", false))
        .await
        .expect_err("the plain entry records Unknown and restricted profiles reject it");
    let CamelError::HostCapability(error) = error else {
        panic!("admission must surface the typed variant, got {error:?}");
    };
    let violation = error
        .violations
        .iter()
        .find(|violation| {
            matches!(
                &violation.requirement,
                HostRequirement::Unclassified(what)
                    if what == "idempotent repository 'store'"
            )
        })
        .unwrap_or_else(|| {
            panic!("expected an unclassified violation naming the repository: {error}")
        });
    assert_eq!(violation.location, "steps[0].idempotent_consumer");
    assert!(
        error.to_string().contains("idempotent repository 'store'"),
        "rendered error must name the repository kind and name: {error}"
    );
}
