//! Integration tests for the Redis-backed service repositories
//! (`camel-redis-repo`) wired through `Camel.toml` configuration.
//!
//! Cache section: proves `cache_repo.backend = "redis"` registers a working
//! repository — set/get round-trip with the EXAT stale-retention window,
//! in-band expiry with `peek_stale`, `clear` scoped to the repository prefix,
//! `invalidate_prefix` scoped to one namespace, and registration coexisting
//! with the default `memory` backend.
//!
//! Idempotent section: `add`/`contains`/`remove` semantics over SET NX,
//! `clear` scoped to the `camel:idem` prefix while a cache repository
//! sharing the same Redis database keeps its keys, and registration through
//! `[default.idempotent_repo]` coexisting with the default `memory` backend.
//!
//! Reserved-claim section: the shared fenced-reservation conformance suite
//! (`camel_core::idempotent::conformance`) runs end-to-end against a live
//! Redis repository, and the raw `1` / `claimed:{token}` encodings are read
//! back from the server directly.
//!
//! Sentinel section: a cache repository selected by `sentinel_nodes` +
//! `master_name` (no `url`) connects to the master the sentinels resolve.
//! A `db = 2` variant proves the database index reaches the data-node
//! connection: the key lives on db 2 of the resolved master, not db 0.
//! A second, authenticated topology proves the `password` field reaches
//! the data nodes: the master runs `requirepass`, the sentinel stays
//! unauthenticated, and a bare client is rejected with NOAUTH.
//! A third topology switches the data nodes to ACL users: the repository
//! authenticates as the named user (`username` + `password`) the sentinel
//! also uses, while password-only and bare clients are rejected.
//! A failover on that ACL topology proves the repository recovers from a
//! sentinel-driven master switch: it re-resolves the new master,
//! re-authenticates as the named user, and re-selects `db = 2`.
//!
//! Each cache/idempotent test provisions its own Redis container so
//! keyspaces stay isolated. The sentinel test provisions the shared
//! master + replica + sentinel topology described below.
//!
//! **Requires Docker to be running.** Tests will fail if Docker is unavailable.
//!
//! **Requires `integration-tests` feature to compile and run.**

#![cfg(feature = "integration-tests")]

mod support;

use camel_api::ClaimOutcome;
use camel_api::CommitOutcome;
use camel_api::ComponentMetrics;
use camel_api::IdempotentRepository;
use camel_api::ReservationToken;
use camel_api::cache::{CacheEntry, ContentType};
use camel_api::metrics::MetricsHandle;
use camel_component_api::test_support::{TEST_LOCK_DEADLINE, acquire_deadline};
use camel_config::CamelConfig;
use camel_core::idempotent::conformance::ExpireClaim;
use camel_core::idempotent::conformance::run_idempotent_reservation_conformance;
use camel_redis_repo::RedisIdempotentRepository;
use camel_redis_repo::{GeoUnit, RedisCacheRepository, RedisEndpointConfig};
use redis::AsyncCommands;
use std::sync::Arc;
use std::time::{Duration, Instant};
use testcontainers::ContainerAsync;
use testcontainers::GenericImage;
use testcontainers::ImageExt;
use testcontainers::core::{ContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;

/// Redis image this suite requires. The `testcontainers-modules` default
/// (redis 5.0) predates `SET ... EXAT` (Redis 6.2), which the repository's
/// stale-retention window relies on.
const REDIS_IMAGE_TAG: &str = "7-alpine";

/// Starts a dedicated Redis container for one test. Keep the returned
/// container alive for the duration of the test: dropping it removes it.
async fn own_redis() -> (ContainerAsync<GenericImage>, String) {
    let container = GenericImage::new("redis", REDIS_IMAGE_TAG)
        .with_exposed_port(ContainerPort::Tcp(6379))
        .with_wait_for(WaitFor::message_on_stdout("Ready to accept connections"))
        .start()
        .await
        .expect("Redis container failed to start");
    let port = container
        .get_host_port_ipv4(6379)
        .await
        .expect("Redis port not available");
    (container, format!("redis://127.0.0.1:{port}"))
}

fn cache_entry() -> CacheEntry {
    CacheEntry {
        bytes: b"redis-repo-payload".to_vec(),
        payload_path: None,
        content_type: ContentType::Bytes,
        expires_at: None,
    }
}

/// A `[default.cache_repo]` TOML block selecting the redis backend at `url`.
fn cache_repo_toml(url: &str, stale_retention: &str) -> String {
    format!(
        r#"
[default.cache_repo]
backend = "redis"
url = "{url}"
stale_retention = "{stale_retention}"
"#
    )
}

/// Write `toml_str` into a tempdir `Camel.toml` and load it through the same
/// `CamelConfig::from_file` path `camel run` uses.
fn load_camel_toml(toml_str: &str) -> CamelConfig {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let path = dir.path().join("Camel.toml");
    std::fs::write(&path, toml_str).expect("write Camel.toml");
    CamelConfig::from_file(path.to_str().unwrap()).expect("Camel.toml loads")
}

/// Write the redis `cache_repo` config for `url`, load it, and build the
/// context (eager redis connect included).
async fn context_with_redis_cache(url: &str, stale_retention: &str) -> camel_core::CamelContext {
    let cfg = load_camel_toml(&cache_repo_toml(url, stale_retention));
    CamelConfig::configure_context(&cfg)
        .await
        .expect("context builds with redis cache_repo")
}

async fn raw_connection(url: &str) -> redis::aio::MultiplexedConnection {
    let client = redis::Client::open(url.to_string()).expect("raw client opens");
    client
        .get_multiplexed_async_connection()
        .await
        .expect("raw connection established")
}

/// Fallible `raw_connection` for readiness probes: `None` when the server
/// is not accepting connections yet.
async fn try_raw_connection(url: &str) -> Option<redis::aio::MultiplexedConnection> {
    let client = redis::Client::open(url.to_string()).ok()?;
    client.get_multiplexed_async_connection().await.ok()
}

// ===========================================================================
// Registration and round-trip
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn cache_roundtrip_and_ttl() {
    let (_container, url) = own_redis().await;
    let ctx = context_with_redis_cache(&url, "30s").await;

    let repo = ctx
        .cache_repository("redis")
        .expect("redis cache repository registered when backend = redis");
    assert_eq!(repo.name(), "redis");
    assert!(
        ctx.cache_repository("memory").is_some(),
        "default memory cache repository must stay resolvable"
    );

    repo.set("k", cache_entry(), Some(Duration::from_secs(60)))
        .await
        .expect("set succeeds");
    let got = repo.get("k").await.expect("get succeeds");
    let got = got.expect("entry is present before expiry");
    assert_eq!(got.bytes, cache_entry().bytes);
    assert_eq!(got.content_type, ContentType::Bytes);
    assert!(got.expires_at.is_some(), "entry carries expires_at");

    // EXAT = now + 60s ttl + 30s stale retention -> raw TTL ~90s.
    let mut conn = raw_connection(&url).await;
    let ttl: i64 = conn.ttl("camel:cache:redis:k").await.expect("TTL reads");
    assert!(
        ttl > 60 && ttl <= 100,
        "raw TTL must land in (60, 100] seconds, got {ttl}"
    );
}

// ===========================================================================
// Configured database index: ?db=2 must reach the executor connection
// ===========================================================================

/// Regression for the `?db=` URL parameter: a cache repository configured
/// with `db=2` must issue its handshake `SELECT 2` so keys land in db 2,
/// not in the default db 0.
#[tokio::test(flavor = "multi_thread")]
async fn cache_repo_writes_to_configured_db_live() {
    let (_container, base_url) = own_redis().await;
    let db_url = format!("{base_url}?db=2");
    let mut verifier_db2 = raw_connection(&format!("{base_url}/2")).await;
    let mut verifier_db0 = raw_connection(&base_url).await;

    let ctx = context_with_redis_cache(&db_url, "30s").await;
    let repo = ctx
        .cache_repository("redis")
        .expect("redis cache repository registered when backend = redis");

    repo.set("k", cache_entry(), Some(Duration::from_secs(60)))
        .await
        .expect("set succeeds");

    let db2: i64 = redis::cmd("DBSIZE")
        .query_async(&mut verifier_db2)
        .await
        .expect("DBSIZE reads on db 2");
    let db0: i64 = redis::cmd("DBSIZE")
        .query_async(&mut verifier_db0)
        .await
        .expect("DBSIZE reads on db 0");
    assert!(db2 >= 1, "cache put must land in db 2, DBSIZE = {db2}");
    assert_eq!(db0, 0, "db 0 must stay empty, DBSIZE = {db0}");
}

// ===========================================================================
// In-band expiry and peek_stale
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn cache_in_band_expiry_and_peek_stale_live() {
    let (_container, url) = own_redis().await;
    // Retention (60s) keeps the entry in Redis after in-band expiry.
    let ctx = context_with_redis_cache(&url, "60s").await;
    let repo = ctx
        .cache_repository("redis")
        .expect("redis repo registered");

    repo.set("k", cache_entry(), Some(Duration::from_millis(1)))
        .await
        .expect("set succeeds");
    tokio::time::sleep(Duration::from_millis(20)).await;

    let fresh = repo.get("k").await.expect("get succeeds");
    assert!(fresh.is_none(), "in-band expired entry must read as absent");
    let stale = repo
        .peek_stale("k")
        .await
        .expect("peek_stale succeeds")
        .expect("stale entry is still readable within retention");
    assert_eq!(stale.bytes, cache_entry().bytes);
}

// ===========================================================================
// clear() scoped to the repository prefix
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn cache_clear_scoped_live() {
    let (_container, url) = own_redis().await;
    let ctx = context_with_redis_cache(&url, "30s").await;
    let repo = ctx
        .cache_repository("redis")
        .expect("redis repo registered");

    // Foreign key outside the cache repository prefix must survive clear().
    let mut conn = raw_connection(&url).await;
    let _: () = conn
        .set("camel:idem:x:y", "foreign")
        .await
        .expect("foreign key inserted");

    repo.set("a", cache_entry(), None).await.expect("set a");
    repo.set("b", cache_entry(), None).await.expect("set b");

    repo.clear().await.expect("clear succeeds");

    let a: bool = conn.exists("camel:cache:redis:a").await.expect("EXISTS a");
    let b: bool = conn.exists("camel:cache:redis:b").await.expect("EXISTS b");
    let foreign: bool = conn.exists("camel:idem:x:y").await.expect("EXISTS foreign");
    assert!(!a, "repo key a must be gone after clear");
    assert!(!b, "repo key b must be gone after clear");
    assert!(foreign, "foreign key outside the prefix must survive clear");
}

// ===========================================================================
// invalidate_prefix scoped to one namespace
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn cache_invalidate_prefix_live() {
    let (_container, url) = own_redis().await;
    let ctx = context_with_redis_cache(&url, "30s").await;
    let repo = ctx
        .cache_repository("redis")
        .expect("redis repo registered");

    repo.set("ns:a", cache_entry(), None)
        .await
        .expect("set ns:a");
    repo.set("other:b", cache_entry(), None)
        .await
        .expect("set other:b");

    let removed = repo
        .invalidate_prefix("ns:")
        .await
        .expect("invalidate_prefix succeeds");
    assert_eq!(removed, 1, "exactly one ns: key must be removed");

    let ns_a = repo.get("ns:a").await.expect("get ns:a");
    let other_b = repo.get("other:b").await.expect("get other:b");
    assert!(ns_a.is_none(), "ns:a must be gone");
    assert!(other_b.is_some(), "other:b must survive");
}

// ===========================================================================
// Registration via full CamelConfig build
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn cache_registration_via_config_live() {
    let (_container, url) = own_redis().await;
    let ctx = context_with_redis_cache(&url, "30s").await;

    let repo = ctx
        .cache_repository("redis")
        .expect("redis cache repository resolves via config");
    assert_eq!(repo.name(), "redis");
    assert!(
        ctx.cache_repository("memory").is_some(),
        "memory backend must remain the default alongside redis"
    );
}

// ===========================================================================
// Idempotent repository: add / contains / remove
// ===========================================================================

/// A `[default.idempotent_repo]` TOML block selecting the redis backend at
/// `url`. The default `camel:idem` key prefix applies.
fn idempotent_repo_toml(url: &str) -> String {
    format!(
        r#"
[default.idempotent_repo]
backend = "redis"
url = "{url}"
"#
    )
}

/// Write the redis `idempotent_repo` config for `url`, load it, and build
/// the context (eager redis connect included).
async fn context_with_redis_idempotent(url: &str) -> camel_core::CamelContext {
    let cfg = load_camel_toml(&idempotent_repo_toml(url));
    CamelConfig::configure_context(&cfg)
        .await
        .expect("context builds with redis idempotent_repo")
}

#[tokio::test(flavor = "multi_thread")]
async fn idempotent_add_contains_remove_live() {
    let (_container, url) = own_redis().await;
    let ctx = context_with_redis_idempotent(&url).await;

    let repo = ctx
        .idempotent_repository("redis")
        .expect("redis idempotent repository registered when backend = redis");
    assert_eq!(repo.name(), "redis");

    assert!(
        repo.add("m-1").await.expect("first add succeeds"),
        "absent key must report newly added"
    );
    assert!(
        !repo.add("m-1").await.expect("re-add succeeds"),
        "present key must report already present"
    );
    assert!(
        repo.contains("m-1").await.expect("contains succeeds"),
        "added key must be contained"
    );
    repo.remove("m-1").await.expect("remove succeeds");
    assert!(
        !repo
            .contains("m-1")
            .await
            .expect("contains after remove succeeds"),
        "removed key must no longer be contained"
    );
}

// ===========================================================================
// Idempotent clear() scoped to the repository prefix
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn idempotent_clear_scoped_live() {
    let (_container, url) = own_redis().await;

    // Both repositories share one Redis database; their default key
    // prefixes (`camel:cache` vs `camel:idem`) differ, which the
    // cross-repository prefix-collision rule requires.
    let toml = format!(
        r#"
[default.cache_repo]
backend = "redis"
url = "{url}"
stale_retention = "30s"

[default.idempotent_repo]
backend = "redis"
url = "{url}"
"#
    );
    let cfg = load_camel_toml(&toml);
    let ctx = CamelConfig::configure_context(&cfg)
        .await
        .expect("context builds with redis cache_repo and idempotent_repo");

    let cache = ctx
        .cache_repository("redis")
        .expect("redis cache repository registered");
    let idem = ctx
        .idempotent_repository("redis")
        .expect("redis idempotent repository registered");

    cache
        .set("shared", cache_entry(), None)
        .await
        .expect("cache set succeeds");
    idem.add("idem-1").await.expect("idempotent add succeeds");

    let mut conn = raw_connection(&url).await;
    let cache_key = "camel:cache:redis:shared";
    let idem_key = "camel:idem:redis:idem-1";
    let cache_before: bool = conn.exists(cache_key).await.expect("EXISTS cache key");
    let idem_before: bool = conn.exists(idem_key).await.expect("EXISTS idem key");
    assert!(
        cache_before,
        "cache key must exist before the idempotent clear"
    );
    assert!(idem_before, "idempotent key must exist before the clear");

    idem.clear().await.expect("idempotent clear succeeds");

    let idem_after: bool = conn.exists(idem_key).await.expect("EXISTS idem key after");
    let cache_after: bool = conn
        .exists(cache_key)
        .await
        .expect("EXISTS cache key after");
    assert!(!idem_after, "idempotent key must be gone after clear");
    assert!(
        cache_after,
        "cache key sharing the database must survive the idempotent clear"
    );
}

// ===========================================================================
// Idempotent registration via full CamelConfig build
// ===========================================================================

#[tokio::test(flavor = "multi_thread")]
async fn idempotent_registration_via_config_live() {
    let (_container, url) = own_redis().await;
    let ctx = context_with_redis_idempotent(&url).await;

    let repo = ctx
        .idempotent_repository("redis")
        .expect("redis idempotent repository resolves via config");
    assert_eq!(repo.name(), "redis");
    assert!(
        ctx.idempotent_repository("memory").is_some(),
        "memory backend must remain the default alongside redis"
    );
}

// ===========================================================================
// Fenced-reservation conformance suite against live Redis
// ===========================================================================

/// The shared fenced-reservation suite (`camel_core::idempotent::conformance`)
/// driven through a live `RedisIdempotentRepository`.
///
/// Forced deletion stands in for server-side expiry: Redis expires a claim
/// with `PX` on its own clock, so `remove` gives the suite the "the claim is
/// gone" observable without waiting. The raw encoding is then read back over
/// a separate connection: a committed record is exactly `1` with no TTL, a
/// live claim is `claimed:{token}`, and committing a claim rewrites it to
/// `1` while dropping the claim's expiry.
#[tokio::test(flavor = "multi_thread")]
async fn idempotent_reservation_conformance_live() {
    let (_container, url) = own_redis().await;
    let repo = RedisIdempotentRepository::connect(
        "default",
        &redis_endpoint(&url),
        "camel:idem",
        // Live suite: lever-off metrics facade, compile-only wiring.
        ComponentMetrics::new(Arc::new(MetricsHandle::new()), "redis", false),
    )
    .await
    .expect("redis idempotent repository connects directly");
    let repo: Arc<dyn IdempotentRepository> = Arc::new(repo);

    let expirer = Arc::clone(&repo);
    let expire_claim: ExpireClaim = Arc::new(move |key: &str| {
        let expirer = Arc::clone(&expirer);
        let key = key.to_string();
        Box::pin(async move {
            expirer
                .remove(&key)
                .await
                .expect("forced expiry deletes the claim");
        })
    });

    run_idempotent_reservation_conformance(Arc::clone(&repo), expire_claim).await;

    // Raw encoding, read from the server rather than the typed outcomes the
    // suite already checked.
    let mut conn = raw_connection(&url).await;

    assert!(
        repo.add("conf/raw-committed")
            .await
            .expect("add over an absent key succeeds"),
        "the committed fixture key must start absent"
    );
    let committed: Option<String> = conn
        .get("camel:idem:default:conf/raw-committed")
        .await
        .expect("raw GET of the committed key succeeds");
    assert_eq!(
        committed.as_deref(),
        Some("1"),
        "a committed record must be stored as exactly \"1\""
    );

    let raw_token = ReservationToken::new("raw-token").expect("raw-token is a valid token");
    assert_eq!(
        repo.claim("conf/raw-claimed", &raw_token, Duration::from_secs(60))
            .await
            .expect("claim over an absent key succeeds"),
        ClaimOutcome::Claimed,
        "the claim fixture must win on an absent key"
    );
    let claimed: Option<String> = conn
        .get("camel:idem:default:conf/raw-claimed")
        .await
        .expect("raw GET of the claimed key succeeds");
    let claimed = claimed.expect("a live claim must keep its key present");
    assert!(
        claimed.starts_with("claimed:"),
        "a live claim must be stored as claimed:{{token}}, got {claimed:?}"
    );
    assert_eq!(
        claimed, "claimed:raw-token",
        "the stored claim must carry the claiming token verbatim"
    );

    // Claim-then-commit: the same key becomes a committed record, stored as
    // `1` with no expiry (the claim's PX must be dropped by the commit).
    assert_eq!(
        repo.commit("conf/raw-claimed", &raw_token)
            .await
            .expect("commit by the claim owner succeeds"),
        CommitOutcome::Committed,
        "the owner commit must succeed on a live claim"
    );
    let committed_after_claim: Option<String> = conn
        .get("camel:idem:default:conf/raw-claimed")
        .await
        .expect("raw GET of the claim-then-commit key succeeds");
    assert_eq!(
        committed_after_claim.as_deref(),
        Some("1"),
        "a claim committed by its owner must be stored as exactly \"1\""
    );

    for key in [
        "camel:idem:default:conf/raw-claimed",
        "camel:idem:default:conf/raw-committed",
    ] {
        let pttl: i64 = conn.pttl(key).await.expect("raw PTTL reads");
        assert_eq!(pttl, -1, "committed record {key} must carry no expiry");
    }
}

// ===========================================================================
// Geo: geo_add / geo_search_radius / geo_search_box on the concrete repo
// ===========================================================================

/// Direct `redis://` endpoint config for `url`, bypassing Camel.toml.
fn redis_endpoint(url: &str) -> RedisEndpointConfig {
    RedisEndpointConfig::from_uri(url).expect("redis:// endpoint parses")
}

/// Builds a cache repository named `name` against `url` with the default
/// `camel:cache` key prefix, mirroring the config-path defaults. The geo
/// surface lives on the concrete `RedisCacheRepository`, so these tests
/// connect it directly instead of resolving it through the context.
async fn direct_redis_cache_repo(name: &str, url: &str) -> RedisCacheRepository {
    RedisCacheRepository::connect(
        name,
        &redis_endpoint(url),
        "camel:cache",
        Duration::from_secs(30),
        // Live suite: lever-off metrics facade, compile-only wiring.
        ComponentMetrics::new(Arc::new(MetricsHandle::new()), "redis", false),
    )
    .await
    .expect("redis cache repository connects directly")
}

#[tokio::test(flavor = "multi_thread")]
async fn geo_repo_roundtrip() {
    let (_container, url) = own_redis().await;
    let repo = direct_redis_cache_repo("geo", &url).await;

    assert_eq!(
        repo.geo_add("sicily", 13.361389, 38.115556, "Palermo")
            .await
            .expect("geo_add Palermo succeeds"),
        1,
        "first geo_add must report one newly added member"
    );
    assert_eq!(
        repo.geo_add("sicily", 15.087269, 37.502669, "Catania")
            .await
            .expect("geo_add Catania succeeds"),
        1,
        "second geo_add must report one newly added member"
    );

    let radius = repo
        .geo_search_radius("sicily", 15.0, 37.0, 400.0, GeoUnit::Kilometers)
        .await
        .expect("geo_search_radius succeeds");
    let radius_members: Vec<&str> = radius.iter().map(|r| r.member.as_str()).collect();
    assert_eq!(
        radius_members.len(),
        2,
        "both Sicilian cities must be within 400 km, got {radius_members:?}"
    );
    assert!(
        radius_members.contains(&"Palermo"),
        "Palermo missing from radius search: {radius_members:?}"
    );
    assert!(
        radius_members.contains(&"Catania"),
        "Catania missing from radius search: {radius_members:?}"
    );
    for row in &radius {
        assert!(
            row.distance > 0.0 && row.distance <= 400.0,
            "distance must be positive and within the requested 400 km radius, got {row:?}"
        );
    }

    let boxed = repo
        .geo_search_box("sicily", 15.0, 37.0, 400.0, 400.0, GeoUnit::Kilometers)
        .await
        .expect("geo_search_box succeeds");
    let box_members: Vec<&str> = boxed.iter().map(|r| r.member.as_str()).collect();
    assert!(
        box_members.contains(&"Palermo") && box_members.contains(&"Catania"),
        "both Sicilian cities must be inside the 400x400 km box, got {box_members:?}"
    );
    for row in &boxed {
        assert!(
            row.distance > 0.0,
            "box search must return WITHDIST distances, positive for every row, got {row:?}"
        );
    }

    let nowhere = repo
        .geo_search_radius("nowhere", 15.0, 37.0, 400.0, GeoUnit::Kilometers)
        .await
        .expect("geo_search_radius on an absent key succeeds");
    assert!(
        nowhere.is_empty(),
        "searching an absent key must return empty, got {nowhere:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn geo_repo_namespace_isolation() {
    let (_container, url) = own_redis().await;
    let west = direct_redis_cache_repo("geo-west", &url).await;
    let east = direct_redis_cache_repo("geo-east", &url).await;

    west.geo_add("sicily", 13.361389, 38.115556, "Palermo")
        .await
        .expect("geo_add into the west namespace succeeds");

    let foreign = east
        .geo_search_radius("sicily", 15.0, 37.0, 400.0, GeoUnit::Kilometers)
        .await
        .expect("geo_search_radius on the foreign namespace succeeds");
    assert!(
        foreign.is_empty(),
        "the east repository must not see the west repository's geo set, got {foreign:?}"
    );
}

// ===========================================================================
// Sentinel: cache repository selected by sentinel_nodes + master_name
// ===========================================================================

/// Fixed host ports + same-label stale removal make concurrent
/// sentinel-topology tests kill each other's containers; every
/// sentinel-topology test in this file holds this guard for its whole body.
static SENTINEL_TOPOLOGY_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Sentinel topology ports for this suite. They differ from the
/// `redis_sentinel_test.rs` ports (16379/16380/26379) so the two test
/// binaries can never collide on the fixed host ports or on each other's
/// stale containers, even when both run in one CI job.
const SENT_MASTER_PORT: u16 = 17379;
const SENT_REPLICA_PORT: u16 = 17380;
const SENT_SENTINEL_PORT: u16 = 27379;
const SENT_MASTER_NAME: &str = "mymaster";

/// Labels this suite's sentinel container so a previous crashed run can be
/// identified and removed before the fixed ports are bound again.
const SENTINEL_LABEL_KEY: &str = "org.rust-camel.redis-repositories-sentinel";
const SENTINEL_LABEL_VALUE: &str = "true";

/// Force-removes sentinel containers left by a previous crashed run of this
/// suite (best-effort, mirroring `redis_sentinel_test.rs`).
async fn remove_stale_sentinel_containers() {
    use std::collections::HashMap;

    let docker = match bollard::Docker::connect_with_local_defaults() {
        Ok(d) => d,
        Err(_) => return,
    };
    let mut filters: HashMap<String, Vec<String>> = HashMap::new();
    filters.insert(
        "label".to_string(),
        vec![format!("{SENTINEL_LABEL_KEY}={SENTINEL_LABEL_VALUE}")],
    );
    let options = bollard::query_parameters::ListContainersOptionsBuilder::default()
        .all(true)
        .filters(&filters)
        .build();
    let stale = match docker.list_containers(Some(options)).await {
        Ok(list) => list,
        Err(_) => return,
    };
    let remove = bollard::query_parameters::RemoveContainerOptionsBuilder::default()
        .force(true)
        .build();
    for container in stale {
        if let Some(id) = container.id {
            let _ = docker.remove_container(&id, Some(remove.clone())).await;
        }
    }
}

/// Starts the sentinel topology the same way `redis_sentinel_test.rs` does:
/// one container running a master on `SENT_MASTER_PORT`, a replica on
/// `SENT_REPLICA_PORT` announcing itself as `127.0.0.1:SENT_REPLICA_PORT`,
/// and a sentinel on `SENT_SENTINEL_PORT` monitoring `SENT_MASTER_NAME`
/// with quorum 1, each port published with the same number on the host.
/// This suite never triggers a failover, so readiness only waits for the
/// sentinel to track the initial master — the replica-connected gate that
/// failover tests need is unnecessary here.
async fn sentinel_topology() -> ContainerAsync<GenericImage> {
    remove_stale_sentinel_containers().await;

    let script = format!(
        "set -e\n\
         redis-server --port {SENT_MASTER_PORT} --daemonize yes\n\
         until redis-cli -p {SENT_MASTER_PORT} ping | grep -q PONG; do sleep 0.1; done\n\
         redis-server --port {SENT_REPLICA_PORT} --daemonize yes \
         --slaveof 127.0.0.1 {SENT_MASTER_PORT} \
         --slave-announce-ip 127.0.0.1 \
         --slave-announce-port {SENT_REPLICA_PORT}\n\
         until redis-cli -p {SENT_REPLICA_PORT} ping | grep -q PONG; do sleep 0.1; done\n\
         printf 'port {SENT_SENTINEL_PORT}\\n\
         sentinel monitor {SENT_MASTER_NAME} 127.0.0.1 {SENT_MASTER_PORT} 1\\n\
         sentinel down-after-milliseconds {SENT_MASTER_NAME} 2000\\n\
         sentinel failover-timeout {SENT_MASTER_NAME} 10000\\n\
         sentinel parallel-syncs {SENT_MASTER_NAME} 1\\n' > /tmp/sentinel.conf\n\
         exec redis-sentinel /tmp/sentinel.conf\n"
    );

    let image = GenericImage::new("redis", REDIS_IMAGE_TAG)
        .with_cmd(["sh", "-c", &script])
        .with_label(SENTINEL_LABEL_KEY, SENTINEL_LABEL_VALUE)
        .with_mapped_port(SENT_MASTER_PORT, ContainerPort::Tcp(SENT_MASTER_PORT))
        .with_mapped_port(SENT_REPLICA_PORT, ContainerPort::Tcp(SENT_REPLICA_PORT))
        .with_mapped_port(SENT_SENTINEL_PORT, ContainerPort::Tcp(SENT_SENTINEL_PORT))
        .with_ready_conditions(vec![WaitFor::message_on_stdout("+monitor")]);

    image
        .start()
        .await
        .expect("redis sentinel topology failed to start")
}

/// Current master port as tracked by the sentinel, when it reports the
/// expected loopback address.
async fn sentinel_master_port() -> Option<u16> {
    let mut conn = try_raw_connection(&format!("redis://127.0.0.1:{SENT_SENTINEL_PORT}")).await?;
    let (ip, port): (String, String) = redis::cmd("SENTINEL")
        .arg("get-master-addr-by-name")
        .arg(SENT_MASTER_NAME)
        .query_async(&mut conn)
        .await
        .ok()?;
    if ip == "127.0.0.1" {
        port.parse().ok()
    } else {
        None
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_sentinel_selected_by_config_live() {
    let _guard = acquire_deadline(
        &SENTINEL_TOPOLOGY_LOCK,
        "SENTINEL_TOPOLOGY_LOCK (redis repositories)",
        TEST_LOCK_DEADLINE,
    )
    .await;
    let _container = sentinel_topology().await;
    support::wait::wait_until(
        "sentinel tracks the master",
        Duration::from_secs(30),
        Duration::from_millis(250),
        || async { Ok(sentinel_master_port().await == Some(SENT_MASTER_PORT)) },
    )
    .await
    .expect("sentinel topology never became ready");

    // `sentinel_nodes` + `master_name` select the topology; no `url` is
    // set. Node entries are bare host:port, as the redis-failover spec
    // scenario writes them.
    let toml = format!(
        r#"
[default.cache_repo]
backend = "redis"
sentinel_nodes = ["127.0.0.1:{SENT_SENTINEL_PORT}"]
master_name = "{SENT_MASTER_NAME}"
stale_retention = "30s"
"#
    );
    let cfg = load_camel_toml(&toml);
    let ctx = CamelConfig::configure_context(&cfg)
        .await
        .expect("context builds with sentinel-selected redis cache_repo");

    let repo = ctx
        .cache_repository("redis")
        .expect("redis cache repository resolves via sentinel config");
    assert_eq!(repo.name(), "redis");

    repo.set("k", cache_entry(), None)
        .await
        .expect("set succeeds against the sentinel-resolved master");
    let got = repo
        .get("k")
        .await
        .expect("get succeeds")
        .expect("entry is present on the master");
    assert_eq!(got.bytes, cache_entry().bytes);

    // The write must be visible on the node the sentinels call master —
    // proving the repository connection targeted it, not a fixed address.
    let master_port = sentinel_master_port()
        .await
        .expect("sentinel reports a master after the round-trip");
    let mut master = raw_connection(&format!("redis://127.0.0.1:{master_port}")).await;
    let present: bool = master
        .exists("camel:cache:redis:k")
        .await
        .expect("EXISTS on the master");
    assert!(present, "key must live on the sentinel-resolved master");
}

/// `db = 2` on a sentinel-selected `cache_repo` must land the keyspace on
/// database 2 of the resolved master, leaving the default database 0
/// untouched. EXISTS probes only — no DBSIZE, which keys from other
/// databases or suites sharing the node could inflate.
#[tokio::test(flavor = "multi_thread")]
async fn cache_sentinel_db_select_live() {
    let _guard = acquire_deadline(
        &SENTINEL_TOPOLOGY_LOCK,
        "SENTINEL_TOPOLOGY_LOCK (redis repositories)",
        TEST_LOCK_DEADLINE,
    )
    .await;
    let _container = sentinel_topology().await;
    support::wait::wait_until(
        "sentinel tracks the master",
        Duration::from_secs(30),
        Duration::from_millis(250),
        || async { Ok(sentinel_master_port().await == Some(SENT_MASTER_PORT)) },
    )
    .await
    .expect("sentinel topology never became ready");

    // Same sentinel selection as the test above, plus `db = 2`: the
    // repository must SELECT database 2 on the resolved master.
    let toml = format!(
        r#"
[default.cache_repo]
backend = "redis"
sentinel_nodes = ["127.0.0.1:{SENT_SENTINEL_PORT}"]
master_name = "{SENT_MASTER_NAME}"
db = 2
stale_retention = "30s"
"#
    );
    let cfg = load_camel_toml(&toml);
    let ctx = CamelConfig::configure_context(&cfg)
        .await
        .expect("context builds with sentinel-selected redis cache_repo db=2");

    let repo = ctx
        .cache_repository("redis")
        .expect("redis cache repository resolves via sentinel config with db");

    repo.set("db2-k", cache_entry(), None)
        .await
        .expect("set succeeds on db 2 of the sentinel-resolved master");
    let got = repo
        .get("db2-k")
        .await
        .expect("get succeeds on db 2")
        .expect("entry is present on db 2");
    assert_eq!(got.bytes, cache_entry().bytes);

    // The key must exist on db 2 of the node the sentinels call master and
    // be absent from its default db 0 — proving the `db` field reached the
    // data-node connection rather than being silently dropped.
    let master_port = sentinel_master_port()
        .await
        .expect("sentinel reports a master after the round-trip");
    let mut db2 = raw_connection(&format!("redis://127.0.0.1:{master_port}/2")).await;
    let present_db2: bool = db2
        .exists("camel:cache:redis:db2-k")
        .await
        .expect("EXISTS on db 2 of the master");
    assert!(present_db2, "key must live on db 2 of the resolved master");

    let mut db0 = raw_connection(&format!("redis://127.0.0.1:{master_port}/0")).await;
    let present_db0: bool = db0
        .exists("camel:cache:redis:db2-k")
        .await
        .expect("EXISTS on db 0 of the master");
    assert!(
        !present_db0,
        "key must not leak into the default db 0 of the resolved master"
    );
}

// ===========================================================================
// Sentinel with data-node authentication: cache_repo password round-trip
// ===========================================================================

/// Ports for the authenticated sentinel topology. They differ from both
/// the unauthenticated `SENT_*` ports above and the `redis_sentinel_test.rs`
/// ports (16379/16380/26379), so no suite can collide on the fixed host
/// ports or on another suite's stale containers.
const SENT_AUTH_MASTER_PORT: u16 = 17389;
const SENT_AUTH_REPLICA_PORT: u16 = 17390;
const SENT_AUTH_SENTINEL_PORT: u16 = 27389;
const SENT_AUTH_MASTER_NAME: &str = "mymaster";

/// Password the authenticated topology's master requires from clients
/// (`requirepass`) and the replica uses for replication (`masterauth`).
/// The sentinel itself stays unauthenticated; it learns the data-node
/// credential through `sentinel auth-pass`.
const SENT_AUTH_PASSWORD: &str = "master-secret";

/// Labels this suite's authenticated sentinel containers so a previous
/// crashed run can be identified and removed before the fixed ports are
/// bound again. Separate from the unauthenticated label so the two
/// topologies' cleanups never remove each other.
const SENT_AUTH_LABEL_KEY: &str = "org.rust-camel.redis-repositories-sentinel-auth";
const SENT_AUTH_LABEL_VALUE: &str = "true";

/// Force-removes authenticated-topology containers left by a previous
/// crashed run of this suite (best-effort, mirroring the unauthenticated
/// variant above).
async fn remove_stale_sentinel_auth_containers() {
    use std::collections::HashMap;

    let docker = match bollard::Docker::connect_with_local_defaults() {
        Ok(d) => d,
        Err(_) => return,
    };
    let mut filters: HashMap<String, Vec<String>> = HashMap::new();
    filters.insert(
        "label".to_string(),
        vec![format!("{SENT_AUTH_LABEL_KEY}={SENT_AUTH_LABEL_VALUE}")],
    );
    let options = bollard::query_parameters::ListContainersOptionsBuilder::default()
        .all(true)
        .filters(&filters)
        .build();
    let stale = match docker.list_containers(Some(options)).await {
        Ok(list) => list,
        Err(_) => return,
    };
    let remove = bollard::query_parameters::RemoveContainerOptionsBuilder::default()
        .force(true)
        .build();
    for container in stale {
        if let Some(id) = container.id {
            let _ = docker.remove_container(&id, Some(remove.clone())).await;
        }
    }
}

/// Starts the authenticated sentinel topology: the same three-role layout
/// as `sentinel_topology` but with the data nodes requiring the password —
/// master `requirepass`, replica `masterauth` — and the sentinel told the
/// credential via `sentinel auth-pass` so it can keep monitoring the
/// master. The sentinel accepts unauthenticated connections.
async fn sentinel_auth_topology() -> ContainerAsync<GenericImage> {
    remove_stale_sentinel_auth_containers().await;

    let script = format!(
        "set -e\n\
         redis-server --port {SENT_AUTH_MASTER_PORT} \
         --requirepass {SENT_AUTH_PASSWORD} --daemonize yes\n\
         until redis-cli --no-auth-warning -a {SENT_AUTH_PASSWORD} \
         -p {SENT_AUTH_MASTER_PORT} ping | grep -q PONG; do sleep 0.1; done\n\
         redis-server --port {SENT_AUTH_REPLICA_PORT} --daemonize yes \
         --slaveof 127.0.0.1 {SENT_AUTH_MASTER_PORT} \
         --masterauth {SENT_AUTH_PASSWORD} \
         --slave-announce-ip 127.0.0.1 \
         --slave-announce-port {SENT_AUTH_REPLICA_PORT}\n\
         until redis-cli -p {SENT_AUTH_REPLICA_PORT} ping | grep -q PONG; do sleep 0.1; done\n\
         printf 'port {SENT_AUTH_SENTINEL_PORT}\\n\
         sentinel monitor {SENT_AUTH_MASTER_NAME} 127.0.0.1 {SENT_AUTH_MASTER_PORT} 1\\n\
         sentinel auth-pass {SENT_AUTH_MASTER_NAME} {SENT_AUTH_PASSWORD}\\n\
         sentinel down-after-milliseconds {SENT_AUTH_MASTER_NAME} 2000\\n\
         sentinel failover-timeout {SENT_AUTH_MASTER_NAME} 10000\\n\
         sentinel parallel-syncs {SENT_AUTH_MASTER_NAME} 1\\n' > /tmp/sentinel.conf\n\
         exec redis-sentinel /tmp/sentinel.conf\n"
    );

    let image = GenericImage::new("redis", REDIS_IMAGE_TAG)
        .with_cmd(["sh", "-c", &script])
        .with_label(SENT_AUTH_LABEL_KEY, SENT_AUTH_LABEL_VALUE)
        .with_mapped_port(
            SENT_AUTH_MASTER_PORT,
            ContainerPort::Tcp(SENT_AUTH_MASTER_PORT),
        )
        .with_mapped_port(
            SENT_AUTH_REPLICA_PORT,
            ContainerPort::Tcp(SENT_AUTH_REPLICA_PORT),
        )
        .with_mapped_port(
            SENT_AUTH_SENTINEL_PORT,
            ContainerPort::Tcp(SENT_AUTH_SENTINEL_PORT),
        )
        .with_ready_conditions(vec![WaitFor::message_on_stdout("+monitor")]);

    image
        .start()
        .await
        .expect("authenticated redis sentinel topology failed to start")
}

/// Current master port as tracked by the authenticated sentinel, when it
/// reports the expected loopback address.
async fn sentinel_auth_master_port() -> Option<u16> {
    let mut conn =
        try_raw_connection(&format!("redis://127.0.0.1:{SENT_AUTH_SENTINEL_PORT}")).await?;
    let (ip, port): (String, String) = redis::cmd("SENTINEL")
        .arg("get-master-addr-by-name")
        .arg(SENT_AUTH_MASTER_NAME)
        .query_async(&mut conn)
        .await
        .ok()?;
    if ip == "127.0.0.1" {
        port.parse().ok()
    } else {
        None
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_sentinel_data_auth_live() {
    let _guard = acquire_deadline(
        &SENTINEL_TOPOLOGY_LOCK,
        "SENTINEL_TOPOLOGY_LOCK (redis repositories)",
        TEST_LOCK_DEADLINE,
    )
    .await;
    let _container = sentinel_auth_topology().await;
    support::wait::wait_until(
        "authenticated sentinel tracks the master",
        Duration::from_secs(30),
        Duration::from_millis(250),
        || async { Ok(sentinel_auth_master_port().await == Some(SENT_AUTH_MASTER_PORT)) },
    )
    .await
    .expect("authenticated sentinel topology never became ready");

    // Same sentinel selection as the unauthenticated test, plus the
    // data-node credential: `password` must reach the master connection
    // that the sentinel resolves.
    let toml = format!(
        r#"
[default.cache_repo]
backend = "redis"
sentinel_nodes = ["127.0.0.1:{SENT_AUTH_SENTINEL_PORT}"]
master_name = "{SENT_AUTH_MASTER_NAME}"
password = "{SENT_AUTH_PASSWORD}"
stale_retention = "30s"
"#
    );
    let cfg = load_camel_toml(&toml);
    let ctx = CamelConfig::configure_context(&cfg)
        .await
        .expect("context builds with authenticated sentinel cache_repo");

    let repo = ctx
        .cache_repository("redis")
        .expect("redis cache repository resolves via authenticated sentinel config");
    assert_eq!(repo.name(), "redis");

    repo.set("k", cache_entry(), None)
        .await
        .expect("set succeeds against the authenticated master");
    let got = repo
        .get("k")
        .await
        .expect("get succeeds")
        .expect("entry is present on the authenticated master");
    assert_eq!(got.bytes, cache_entry().bytes);

    // The master must reject a raw client WITHOUT the password — proving
    // it truly enforces auth, so the round-trip above could only have
    // worked by authenticating. With `requirepass`, the rejection surfaces
    // either at the multiplexed handshake or on the first command; PING's
    // plain bulk reply keeps a would-be success unambiguous.
    let bare = redis::Client::open(format!("redis://127.0.0.1:{SENT_AUTH_MASTER_PORT}"))
        .expect("bare client parses");
    let bare_err = match bare.get_multiplexed_async_connection().await {
        Err(err) => err.to_string(),
        Ok(mut conn) => redis::cmd("PING")
            .query_async::<String>(&mut conn)
            .await
            .expect_err("unauthenticated PING must be rejected")
            .to_string(),
    };
    assert!(
        bare_err.contains("NOAUTH") || bare_err.contains("WRONGPASS"),
        "expected NOAUTH/WRONGPASS from the authenticated master, got: {bare_err}"
    );
}

// ===========================================================================
// Sentinel with ACL users: cache_repo username + password round-trip
// ===========================================================================

/// Ports for the ACL sentinel topology. They differ from the `SENT_*` and
/// `SENT_AUTH_*` ports above and the `redis_sentinel_test.rs` ports
/// (16379/16380/26379), so no suite can collide on the fixed host ports
/// or on another suite's stale containers.
const SENT_ACL_MASTER_PORT: u16 = 17489;
const SENT_ACL_REPLICA_PORT: u16 = 17490;
const SENT_ACL_SENTINEL_PORT: u16 = 27489;
const SENT_ACL_MASTER_NAME: &str = "mymaster";

/// Password of the ACL `default` user on both data nodes. The topology's
/// readiness probes authenticate as `default` with it.
const SENT_ACL_DEFAULT_PASSWORD: &str = "default-secret";

/// Named ACL user the repository authenticates as on the data nodes. The
/// replica replicates as this user (`--masteruser`/`--masterauth`) and
/// the sentinel monitors the master as it (`sentinel auth-user`/`auth-pass`).
const SENT_ACL_USERNAME: &str = "camel";
const SENT_ACL_PASSWORD: &str = "camel-secret";

/// Labels this suite's ACL sentinel containers so a previous crashed run
/// can be identified and removed before the fixed ports are bound again.
/// Separate from the other two labels so the topologies' cleanups never
/// remove each other.
const SENT_ACL_LABEL_KEY: &str = "org.rust-camel.redis-repositories-sentinel-acl";
const SENT_ACL_LABEL_VALUE: &str = "true";

/// Budget for the post-failover recovery loop: the repository must detect
/// the stale connection, re-resolve the new master through the sentinel,
/// re-authenticate, and re-select `db = 2` within this window.
const SENT_ACL_RECOVERY_DEADLINE: Duration = Duration::from_secs(60);

/// Poll interval of the post-failover recovery loop.
const SENT_ACL_POLL: Duration = Duration::from_millis(100);

/// Force-removes ACL-topology containers left by a previous crashed run
/// of this suite (best-effort, mirroring the variants above).
async fn remove_stale_sentinel_acl_containers() {
    use std::collections::HashMap;

    let docker = match bollard::Docker::connect_with_local_defaults() {
        Ok(d) => d,
        Err(_) => return,
    };
    let mut filters: HashMap<String, Vec<String>> = HashMap::new();
    filters.insert(
        "label".to_string(),
        vec![format!("{SENT_ACL_LABEL_KEY}={SENT_ACL_LABEL_VALUE}")],
    );
    let options = bollard::query_parameters::ListContainersOptionsBuilder::default()
        .all(true)
        .filters(&filters)
        .build();
    let stale = match docker.list_containers(Some(options)).await {
        Ok(list) => list,
        Err(_) => return,
    };
    let remove = bollard::query_parameters::RemoveContainerOptionsBuilder::default()
        .force(true)
        .build();
    for container in stale {
        if let Some(id) = container.id {
            let _ = docker.remove_container(&id, Some(remove.clone())).await;
        }
    }
}

/// Starts the ACL sentinel topology: the same three-role layout as
/// `sentinel_auth_topology`, but the data nodes use ACL users instead of
/// `requirepass` — `default` and the named `camel` user, both with
/// `~* &* +@all`. The replica replicates as `camel` and requires auth itself
/// (so its readiness probe authenticates as `default`), and the sentinel
/// monitors the master as `camel` through `sentinel auth-user`/`auth-pass`.
/// Each ACL rule TOKEN is single-quoted so the shell never treats `>` as
/// a redirect or `&` as a background operator — quoting the whole rule
/// must be avoided: redis-server quotes every command-line option argument
/// itself before building the config line, so `--user 'default on >…'`
/// would become `user "default on >…"` and fatally exit with "Spaces not
/// allowed in ACL usernames".
/// `&*` is mandatory: command-line `--user` rules are loaded with reset
/// semantics, and a user without a channel pattern gets an EMPTY channel
/// list (not all channels) — the sentinel's pub/sub link would then be
/// rejected with `-NOPERM No permissions to access a channel` on every
/// SUBSCRIBE, the link would never establish, and `SENTINEL FAILOVER`
/// would answer NOGOODSLAVE forever because a replica with a dead link is
/// never a promotion candidate.
async fn sentinel_acl_topology() -> ContainerAsync<GenericImage> {
    remove_stale_sentinel_acl_containers().await;

    let script = format!(
        "set -e\n\
         redis-server --port {SENT_ACL_MASTER_PORT} \
         --user default on '>{SENT_ACL_DEFAULT_PASSWORD}' '~*' '&*' +@all \
         --user {SENT_ACL_USERNAME} on '>{SENT_ACL_PASSWORD}' '~*' '&*' +@all \
         --daemonize yes\n\
         until redis-cli --no-auth-warning -a {SENT_ACL_DEFAULT_PASSWORD} \
         -p {SENT_ACL_MASTER_PORT} ping | grep -q PONG; do sleep 0.1; done\n\
         redis-server --port {SENT_ACL_REPLICA_PORT} --daemonize yes \
         --slaveof 127.0.0.1 {SENT_ACL_MASTER_PORT} \
         --masteruser {SENT_ACL_USERNAME} --masterauth {SENT_ACL_PASSWORD} \
         --user default on '>{SENT_ACL_DEFAULT_PASSWORD}' '~*' '&*' +@all \
         --user {SENT_ACL_USERNAME} on '>{SENT_ACL_PASSWORD}' '~*' '&*' +@all \
         --slave-announce-ip 127.0.0.1 \
         --slave-announce-port {SENT_ACL_REPLICA_PORT}\n\
         until redis-cli --no-auth-warning -a {SENT_ACL_DEFAULT_PASSWORD} \
         -p {SENT_ACL_REPLICA_PORT} ping | grep -q PONG; do sleep 0.1; done\n\
         printf 'port {SENT_ACL_SENTINEL_PORT}\\n\
         sentinel monitor {SENT_ACL_MASTER_NAME} 127.0.0.1 {SENT_ACL_MASTER_PORT} 1\\n\
         sentinel auth-user {SENT_ACL_MASTER_NAME} {SENT_ACL_USERNAME}\\n\
         sentinel auth-pass {SENT_ACL_MASTER_NAME} {SENT_ACL_PASSWORD}\\n\
         sentinel down-after-milliseconds {SENT_ACL_MASTER_NAME} 2000\\n\
         sentinel failover-timeout {SENT_ACL_MASTER_NAME} 10000\\n\
         sentinel parallel-syncs {SENT_ACL_MASTER_NAME} 1\\n' > /tmp/sentinel.conf\n\
         exec redis-sentinel /tmp/sentinel.conf\n"
    );

    let image = GenericImage::new("redis", REDIS_IMAGE_TAG)
        .with_cmd(["sh", "-c", &script])
        .with_label(SENT_ACL_LABEL_KEY, SENT_ACL_LABEL_VALUE)
        .with_mapped_port(
            SENT_ACL_MASTER_PORT,
            ContainerPort::Tcp(SENT_ACL_MASTER_PORT),
        )
        .with_mapped_port(
            SENT_ACL_REPLICA_PORT,
            ContainerPort::Tcp(SENT_ACL_REPLICA_PORT),
        )
        .with_mapped_port(
            SENT_ACL_SENTINEL_PORT,
            ContainerPort::Tcp(SENT_ACL_SENTINEL_PORT),
        )
        .with_ready_conditions(vec![WaitFor::message_on_stdout("+monitor")]);

    image
        .start()
        .await
        .expect("acl redis sentinel topology failed to start")
}

/// Current master port as tracked by the ACL sentinel, when it reports
/// the expected loopback address.
async fn sentinel_acl_master_port() -> Option<u16> {
    let mut conn =
        try_raw_connection(&format!("redis://127.0.0.1:{SENT_ACL_SENTINEL_PORT}")).await?;
    let (ip, port): (String, String) = redis::cmd("SENTINEL")
        .arg("get-master-addr-by-name")
        .arg(SENT_ACL_MASTER_NAME)
        .query_async(&mut conn)
        .await
        .ok()?;
    if ip == "127.0.0.1" {
        port.parse().ok()
    } else {
        None
    }
}

/// `INFO replication` from the data node at `port`, authenticated as the
/// named ACL user (both roles enforce auth, so the probe must carry the
/// credential). Returns an empty string on any error — the callers treat
/// that as "not ready yet" and keep polling.
async fn acl_node_info_replication(port: u16) -> String {
    let Ok(client) = redis::Client::open(format!(
        "redis://{SENT_ACL_USERNAME}:{SENT_ACL_PASSWORD}@127.0.0.1:{port}"
    )) else {
        return String::new();
    };
    let Ok(mut conn) = client.get_multiplexed_async_connection().await else {
        return String::new();
    };
    redis::cmd("INFO")
        .arg("replication")
        .query_async::<String>(&mut conn)
        .await
        .unwrap_or_default()
}

/// Issues `SENTINEL FAILOVER` against the ACL sentinel. Async adaptation
/// of `redis_sentinel_test.rs`'s `trigger_failover`: a NOGOODSLAVE reply
/// means sentinel's replica discovery has not yet marked the replica
/// promotable — a topology-warmup condition, retried within a bounded
/// window. Any other error is fatal.
async fn trigger_acl_failover() {
    let give_up = Instant::now() + Duration::from_secs(30);
    loop {
        // Per-op connect/command bounds (lintwiden D4.3): a stall beyond 5s
        // is a loud failure; the give_up deadline still governs NOGOODSLAVE
        // retries.
        let outcome: Result<(), redis::RedisError> = match tokio::time::timeout(
            Duration::from_secs(5),
            try_raw_connection(&format!("redis://127.0.0.1:{SENT_ACL_SENTINEL_PORT}")),
        )
        .await
        .expect("acl sentinel connection attempt stalled beyond 5s in trigger_acl_failover")
        {
            Some(mut conn) => tokio::time::timeout(
                Duration::from_secs(5),
                redis::cmd("SENTINEL")
                    .arg("FAILOVER")
                    .arg(SENT_ACL_MASTER_NAME)
                    .query_async(&mut conn),
            )
            .await
            .expect("SENTINEL FAILOVER command stalled beyond 5s in trigger_acl_failover"),
            None => panic!("acl sentinel connection failed during failover trigger"),
        };
        match outcome {
            Ok(()) => return,
            Err(e)
                if e.to_string().contains("NOGOODSLAVE")
                    || e.to_string().contains("no good slave") =>
            {
                assert!(
                    Instant::now() < give_up,
                    "acl sentinel never obtained a promotable replica: {e}"
                );
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(e) => panic!("SENTINEL FAILOVER command against the acl sentinel: {e}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_sentinel_acl_user_live() {
    let _guard = acquire_deadline(
        &SENTINEL_TOPOLOGY_LOCK,
        "SENTINEL_TOPOLOGY_LOCK (redis repositories)",
        TEST_LOCK_DEADLINE,
    )
    .await;
    let _container = sentinel_acl_topology().await;
    support::wait::wait_until(
        "acl sentinel tracks the master",
        Duration::from_secs(30),
        Duration::from_millis(250),
        || async { Ok(sentinel_acl_master_port().await == Some(SENT_ACL_MASTER_PORT)) },
    )
    .await
    .expect("acl sentinel topology never became ready");

    // Same sentinel selection as the authenticated test, but with the
    // named-user credential pair: `username` + `password` must drive the
    // ACL AUTH handshake on the master the sentinel resolves.
    let toml = format!(
        r#"
[default.cache_repo]
backend = "redis"
sentinel_nodes = ["127.0.0.1:{SENT_ACL_SENTINEL_PORT}"]
master_name = "{SENT_ACL_MASTER_NAME}"
username = "{SENT_ACL_USERNAME}"
password = "{SENT_ACL_PASSWORD}"
stale_retention = "30s"
"#
    );
    let cfg = load_camel_toml(&toml);
    let ctx = CamelConfig::configure_context(&cfg)
        .await
        .expect("context builds with acl sentinel cache_repo");

    let repo = ctx
        .cache_repository("redis")
        .expect("redis cache repository resolves via acl sentinel config");
    assert_eq!(repo.name(), "redis");

    repo.set("acl-k", cache_entry(), None)
        .await
        .expect("set succeeds against the acl master as the named user");
    let got = repo
        .get("acl-k")
        .await
        .expect("get succeeds")
        .expect("entry is present on the acl master");
    assert_eq!(got.bytes, cache_entry().bytes);

    // The master must reject a client that sends only the password: with
    // ACL users, password-only AUTH impersonates `default`, whose password
    // differs. redis-rs folds the server's WRONGPASS reply into its
    // AuthenticationFailed error kind — the raw text never reaches
    // `to_string()` — so the proof asserts that kind instead.
    let password_only = redis::Client::open(format!(
        "redis://:{SENT_ACL_PASSWORD}@127.0.0.1:{SENT_ACL_MASTER_PORT}"
    ))
    .expect("password-only client parses");
    let password_only_err = match password_only.get_multiplexed_async_connection().await {
        Err(err) => err,
        Ok(mut conn) => redis::cmd("PING")
            .query_async::<String>(&mut conn)
            .await
            .expect_err("password-only PING must be rejected"),
    };
    assert!(
        password_only_err.kind() == redis::ErrorKind::AuthenticationFailed
            || password_only_err.to_string().contains("WRONGPASS"),
        "expected WRONGPASS (AuthenticationFailed) from the acl master for the password-only client, got: {password_only_err}"
    );

    // A bare client is rejected too: the `default` user is on but
    // password-protected, so unauthenticated commands fail with NOAUTH.
    let bare = redis::Client::open(format!("redis://127.0.0.1:{SENT_ACL_MASTER_PORT}"))
        .expect("bare client parses");
    let bare_err = match bare.get_multiplexed_async_connection().await {
        Err(err) => err.to_string(),
        Ok(mut conn) => redis::cmd("PING")
            .query_async::<String>(&mut conn)
            .await
            .expect_err("unauthenticated PING must be rejected")
            .to_string(),
    };
    assert!(
        bare_err.contains("NOAUTH") || bare_err.contains("WRONGPASS"),
        "expected NOAUTH/WRONGPASS from the acl master, got: {bare_err}"
    );
}

/// Failover-recovery variant of the ACL topology: after `SENTINEL
/// FAILOVER` promotes the replica, the repository's existing connection
/// points at the demoted node (READONLY / broken connection). The test
/// proves the repository recovers on its own — re-resolving the new
/// master through the sentinel, re-authenticating as the named user, and
/// re-selecting `db = 2` — and that the write is visible on the new
/// master's db 2 only.
#[tokio::test(flavor = "multi_thread")]
async fn cache_sentinel_failover_reauth_live() {
    let started = Instant::now();
    let _guard = acquire_deadline(
        &SENTINEL_TOPOLOGY_LOCK,
        "SENTINEL_TOPOLOGY_LOCK (redis repositories)",
        TEST_LOCK_DEADLINE,
    )
    .await;
    let _container = sentinel_acl_topology().await;
    support::wait::wait_until(
        "acl sentinel tracks the master (failover test)",
        Duration::from_secs(30),
        Duration::from_millis(250),
        || async { Ok(sentinel_acl_master_port().await == Some(SENT_ACL_MASTER_PORT)) },
    )
    .await
    .expect("acl sentinel topology never became ready");
    println!("topology ready after {:?}", started.elapsed());

    // Pre-failover proof the connection works: same credential selection
    // as the acl-user test, plus `db = 2`.
    let toml = format!(
        r#"
[default.cache_repo]
backend = "redis"
sentinel_nodes = ["127.0.0.1:{SENT_ACL_SENTINEL_PORT}"]
master_name = "{SENT_ACL_MASTER_NAME}"
username = "{SENT_ACL_USERNAME}"
password = "{SENT_ACL_PASSWORD}"
db = 2
stale_retention = "30s"
"#
    );
    let cfg = load_camel_toml(&toml);
    let ctx = CamelConfig::configure_context(&cfg)
        .await
        .expect("context builds with acl sentinel cache_repo (db = 2)");
    let repo = ctx
        .cache_repository("redis")
        .expect("redis cache repository resolves via acl sentinel config");

    repo.set("failover-k", cache_entry(), None)
        .await
        .expect("pre-failover set succeeds");
    let got = repo
        .get("failover-k")
        .await
        .expect("pre-failover get succeeds")
        .expect("pre-failover entry is present");
    assert_eq!(got.bytes, cache_entry().bytes);

    // Failover chain. Sentinel announces the switch before the nodes have
    // finished reconfiguring, so each observable step is polled separately.
    let chain = Instant::now();

    // (a) The sentinel currently resolves the original master.
    let old_port = sentinel_acl_master_port()
        .await
        .expect("acl sentinel must resolve the master before failover");
    assert_eq!(old_port, SENT_ACL_MASTER_PORT);

    // (b) The master is truly replicating: one connected replica. The
    // auth-aware probe doubles as the gate sentinel's own discovery uses
    // before it will accept the failover command.
    let step = Instant::now();
    support::wait::wait_until(
        "acl master reports role:master with connected_slaves:1",
        Duration::from_secs(30),
        Duration::from_millis(250),
        || async {
            let info = acl_node_info_replication(old_port).await;
            Ok(info.contains("role:master") && info.contains("connected_slaves:1"))
        },
    )
    .await
    .expect("acl master never reached role:master with connected_slaves:1");
    println!("chain (b) replica-connected gate: {:?}", step.elapsed());

    // (c) Ask the sentinel to promote the replica.
    let step = Instant::now();
    trigger_acl_failover().await;
    println!("chain (c) failover accepted: {:?}", step.elapsed());

    // (d) The sentinel now resolves a different port.
    let step = Instant::now();
    support::wait::wait_until(
        "acl sentinel resolves a new master port",
        Duration::from_secs(30),
        Duration::from_millis(250),
        || async { Ok(matches!(sentinel_acl_master_port().await, Some(p) if p != old_port)) },
    )
    .await
    .expect("acl sentinel never switched to the promoted replica");
    let new_port = sentinel_acl_master_port()
        .await
        .expect("acl sentinel resolves the new master after the switch");
    assert_ne!(new_port, old_port);
    println!("chain (d) master port switch: {:?}", step.elapsed());

    // (e) The old master is fully demoted: role:slave.
    let step = Instant::now();
    support::wait::wait_until(
        "demoted acl node reports role:slave",
        Duration::from_secs(30),
        Duration::from_millis(250),
        || async {
            Ok(acl_node_info_replication(old_port)
                .await
                .contains("role:slave"))
        },
    )
    .await
    .expect("old acl master never reported role:slave");
    println!("chain (e) old node demoted: {:?}", step.elapsed());
    println!("failover chain total: {:?}", chain.elapsed());

    // Post-failover recovery. The first set goes out over the stale
    // connection to the demoted node and must fail (READONLY or a broken
    // connection); success can only come from the repository refreshing
    // its connection: re-resolve via sentinel, re-auth as the named user,
    // re-select db 2. Any error, a missing entry, or a bytes mismatch
    // keeps the loop polling until the deadline.
    let recovery = Instant::now();
    let deadline = Instant::now() + SENT_ACL_RECOVERY_DEADLINE;
    let mut attempts = 0u32;
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            attempts += 1;
            let roundtrip = match repo.set("post-failover-k", cache_entry(), None).await {
                Err(_) => false,
                Ok(()) => match repo.get("post-failover-k").await {
                    Ok(Some(got)) => got.bytes == cache_entry().bytes,
                    _ => false,
                },
            };
            if roundtrip {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "cache_repo never recovered after acl failover within {SENT_ACL_RECOVERY_DEADLINE:?} \
                 ({attempts} attempts) — repository refresh (re-resolve/re-auth/re-select) did not fire"
            );
            tokio::time::sleep(SENT_ACL_POLL).await;
        }
    })
    .await
    .expect(
        "cache must re-auth against the new master within 90s (60s recovery deadline + 50%)",
    );
    println!(
        "recovery: {attempts} attempt(s) in {:?}",
        recovery.elapsed()
    );

    // Final proof against the new master: the recovered write lives on
    // db 2 and not on db 0. The raw URLs carry the ACL credentials
    // because the new master enforces auth.
    let mut verifier_db2 = raw_connection(&format!(
        "redis://{SENT_ACL_USERNAME}:{SENT_ACL_PASSWORD}@127.0.0.1:{new_port}/2"
    ))
    .await;
    let exists_db2: i64 = redis::cmd("EXISTS")
        .arg("camel:cache:redis:post-failover-k")
        .query_async(&mut verifier_db2)
        .await
        .expect("EXISTS on db 2 of the new master");
    assert_eq!(exists_db2, 1, "post-failover key must exist on db 2");

    let mut verifier_db0 = raw_connection(&format!(
        "redis://{SENT_ACL_USERNAME}:{SENT_ACL_PASSWORD}@127.0.0.1:{new_port}/0"
    ))
    .await;
    let exists_db0: i64 = redis::cmd("EXISTS")
        .arg("camel:cache:redis:post-failover-k")
        .query_async(&mut verifier_db0)
        .await
        .expect("EXISTS on db 0 of the new master");
    assert_eq!(exists_db0, 0, "post-failover key must not exist on db 0");
}

// ===========================================================================
// Sentinel control-plane auth: sentinel_username/sentinel_password live
// coverage (rc-nkbb). The sentinel process authenticates with its OWN ACL
// user, DIFFERENT from the data-node ACL users, proving the two credential
// planes are independent through the repository path.
// ===========================================================================

/// Ports for the control-plane-auth topology (distinct from every other
/// suite's fixed ports).
const SENT_CTRL_MASTER_PORT: u16 = 17501;
const SENT_CTRL_SENTINEL_PORT: u16 = 27501;
const SENT_CTRL_MASTER_NAME: &str = "mymaster";

/// ACL user the SENTINEL PROCESS requires from its own clients (the
/// control plane). Distinct from every data-node credential.
const SENT_CTRL_SENTINEL_USERNAME: &str = "svc";
const SENT_CTRL_SENTINEL_PASSWORD: &str = "sentinel-secret";

/// Data-node ACL credentials (same shape as the ACL topology above).
const SENT_CTRL_DATA_USERNAME: &str = "camel";
const SENT_CTRL_DATA_PASSWORD: &str = "camel-secret";
const SENT_CTRL_DEFAULT_PASSWORD: &str = "default-secret";

/// Labels this suite's control-plane topology containers for stale cleanup.
const SENT_CTRL_LABEL_KEY: &str = "org.rust-camel.redis-repositories-sentinel-ctrl";
const SENT_CTRL_LABEL_VALUE: &str = "true";

async fn remove_stale_sentinel_ctrl_containers() {
    use std::collections::HashMap;

    let docker = match bollard::Docker::connect_with_local_defaults() {
        Ok(d) => d,
        Err(_) => return,
    };
    let mut filters: HashMap<String, Vec<String>> = HashMap::new();
    filters.insert(
        "label".to_string(),
        vec![format!("{SENT_CTRL_LABEL_KEY}={SENT_CTRL_LABEL_VALUE}")],
    );
    let options = bollard::query_parameters::ListContainersOptionsBuilder::default()
        .all(true)
        .filters(&filters)
        .build();
    let stale = match docker.list_containers(Some(options)).await {
        Ok(list) => list,
        Err(_) => return,
    };
    let remove = bollard::query_parameters::RemoveContainerOptionsBuilder::default()
        .force(true)
        .build();
    for container in stale {
        if let Some(id) = container.id {
            let _ = docker.remove_container(&id, Some(remove.clone())).await;
        }
    }
}

/// Boots one ACL master plus a sentinel whose OWN client surface requires
/// the control-plane ACL user (`user default off`, named user on). The
/// sentinel monitors the master through the data-plane `camel` user
/// (`sentinel auth-user`/`auth-pass`), so both planes carry credentials,
/// and they are DIFFERENT credentials — the exact confusion surface
/// rc-swzq's error guidance names.
async fn sentinel_ctrl_topology() -> ContainerAsync<GenericImage> {
    remove_stale_sentinel_ctrl_containers().await;

    let script = format!(
        "set -e\n\
         redis-server --port {SENT_CTRL_MASTER_PORT} \
         --user default on '>{SENT_CTRL_DEFAULT_PASSWORD}' '~*' '&*' +@all \
         --user {SENT_CTRL_DATA_USERNAME} on '>{SENT_CTRL_DATA_PASSWORD}' '~*' '&*' +@all \
         --daemonize yes\n\
         until redis-cli --no-auth-warning -a {SENT_CTRL_DEFAULT_PASSWORD} \
         -p {SENT_CTRL_MASTER_PORT} ping | grep -q PONG; do sleep 0.1; done\n\
         printf 'port {SENT_CTRL_SENTINEL_PORT}\\n\
         user default off\\n\
         user {SENT_CTRL_SENTINEL_USERNAME} on >{SENT_CTRL_SENTINEL_PASSWORD} ~* &* +@all\\n\
         sentinel monitor {SENT_CTRL_MASTER_NAME} 127.0.0.1 {SENT_CTRL_MASTER_PORT} 1\\n\
         sentinel auth-user {SENT_CTRL_MASTER_NAME} {SENT_CTRL_DATA_USERNAME}\\n\
         sentinel auth-pass {SENT_CTRL_MASTER_NAME} {SENT_CTRL_DATA_PASSWORD}\\n\
         sentinel down-after-milliseconds {SENT_CTRL_MASTER_NAME} 2000\\n' > /tmp/sentinel.conf\n\
         exec redis-sentinel /tmp/sentinel.conf\n"
    );

    let image = GenericImage::new("redis", REDIS_IMAGE_TAG)
        .with_cmd(["sh", "-c", &script])
        .with_label(SENT_CTRL_LABEL_KEY, SENT_CTRL_LABEL_VALUE)
        .with_mapped_port(
            SENT_CTRL_MASTER_PORT,
            ContainerPort::Tcp(SENT_CTRL_MASTER_PORT),
        )
        .with_mapped_port(
            SENT_CTRL_SENTINEL_PORT,
            ContainerPort::Tcp(SENT_CTRL_SENTINEL_PORT),
        )
        .with_ready_conditions(vec![WaitFor::message_on_stdout("+monitor")]);

    image
        .start()
        .await
        .expect("control-plane-auth sentinel topology failed to start")
}

/// Master port as resolved by the control-plane-auth sentinel, queried as
/// the sentinel's own ACL user (proves the control-plane credential works
/// on the raw path too).
async fn sentinel_ctrl_master_port() -> Option<u16> {
    let mut conn = try_raw_connection(&format!(
        "redis://{SENT_CTRL_SENTINEL_USERNAME}:{SENT_CTRL_SENTINEL_PASSWORD}@127.0.0.1:{SENT_CTRL_SENTINEL_PORT}"
    ))
    .await?;
    let (ip, port): (String, String) = redis::cmd("SENTINEL")
        .arg("get-master-addr-by-name")
        .arg(SENT_CTRL_MASTER_NAME)
        .query_async(&mut conn)
        .await
        .ok()?;
    if ip == "127.0.0.1" {
        port.parse().ok()
    } else {
        None
    }
}

/// Both credential planes authenticate independently through the repository
/// path: the sentinel link uses the control-plane user, the resolved master
/// link uses the data-plane user, and the round-trip only succeeds when
/// BOTH are right.
#[tokio::test(flavor = "multi_thread")]
async fn cache_sentinel_control_plane_auth_live() {
    let _guard = acquire_deadline(
        &SENTINEL_TOPOLOGY_LOCK,
        "SENTINEL_TOPOLOGY_LOCK (redis repositories)",
        TEST_LOCK_DEADLINE,
    )
    .await;
    let _container = sentinel_ctrl_topology().await;
    support::wait::wait_until(
        "control-plane-auth sentinel tracks the master",
        Duration::from_secs(30),
        Duration::from_millis(250),
        || async { Ok(sentinel_ctrl_master_port().await == Some(SENT_CTRL_MASTER_PORT)) },
    )
    .await
    .expect("control-plane-auth sentinel topology never became ready");

    let toml = format!(
        r#"
[default.cache_repo]
backend = "redis"
sentinel_nodes = ["127.0.0.1:{SENT_CTRL_SENTINEL_PORT}"]
master_name = "{SENT_CTRL_MASTER_NAME}"
sentinel_username = "{SENT_CTRL_SENTINEL_USERNAME}"
sentinel_password = "{SENT_CTRL_SENTINEL_PASSWORD}"
username = "{SENT_CTRL_DATA_USERNAME}"
password = "{SENT_CTRL_DATA_PASSWORD}"
stale_retention = "30s"
"#
    );
    let cfg = load_camel_toml(&toml);
    let ctx = CamelConfig::configure_context(&cfg)
        .await
        .expect("context builds with both credential planes set");

    let repo = ctx
        .cache_repository("redis")
        .expect("redis cache repository resolves via control-plane-auth sentinel config");

    repo.set("ctrl-plane-k", cache_entry(), None)
        .await
        .expect("set succeeds with sentinel auth AND data auth as distinct users");
    let got = repo
        .get("ctrl-plane-k")
        .await
        .expect("get succeeds")
        .expect("entry is present");
    assert_eq!(got.bytes, cache_entry().bytes);

    // Confusion 1 (rc-swzq live): the DATA password sent to the SENTINEL
    // plane. configure_context's eager connect must fail, and the error
    // must name the sentinel credential plane (hint guidance landed with
    // rc-swzq) instead of a bare WRONGPASS.
    let confused = format!(
        r#"
[default.cache_repo]
backend = "redis"
sentinel_nodes = ["127.0.0.1:{SENT_CTRL_SENTINEL_PORT}"]
master_name = "{SENT_CTRL_MASTER_NAME}"
sentinel_username = "{SENT_CTRL_SENTINEL_USERNAME}"
sentinel_password = "{SENT_CTRL_DATA_PASSWORD}"
username = "{SENT_CTRL_DATA_USERNAME}"
password = "{SENT_CTRL_DATA_PASSWORD}"
stale_retention = "30s"
"#
    );
    let cfg = load_camel_toml(&confused);
    let err = match CamelConfig::configure_context(&cfg).await {
        Err(e) => e,
        Ok(_) => panic!("data password on the sentinel plane must fail the eager connect"),
    };
    let msg = err.to_string();
    assert!(
        msg.contains("Hint:") && msg.contains("sentinel_username"),
        "the auth failure must carry the rc-swzq credential-plane guidance, got: {msg}"
    );

    // Confusion 2 (raw control): the SENTINEL password sent to the DATA
    // plane is rejected by the master with WRONGPASS.
    let data_reject = try_raw_connection(&format!(
        "redis://{SENT_CTRL_DATA_USERNAME}:{SENT_CTRL_SENTINEL_PASSWORD}@127.0.0.1:{SENT_CTRL_MASTER_PORT}"
    ))
    .await;
    assert!(
        data_reject.is_none(),
        "the master must reject the sentinel-plane password on the data plane"
    );
}
