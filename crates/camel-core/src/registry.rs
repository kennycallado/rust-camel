//! Generic `NamedRegistry<T>` — a fallible (duplicate-detecting) named object registry.
//!
//! Unlike the auth crate's `NamedRegistry` (DashMap-based, infallible `register()`),
//! this registry uses `Mutex<HashMap>` so that `register()` can reject duplicates
//! with `Err(RegistryError::AlreadyRegistered)`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use camel_api::HostRequirements;
use camel_api::IdempotentRepository;

/// Error returned by `NamedRegistry::register`.
#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    /// A value with this name is already registered.
    #[error("already registered: {0}")]
    AlreadyRegistered(String),
}

/// A named registry with duplicate detection.
///
/// # Fallible registration
///
/// Unlike the auth crate's DashMap-based `NamedRegistry` (which silently
/// overwrites), this registry's `register()` returns
/// `Err(RegistryError::AlreadyRegistered)` if the name is taken.
///
/// Returns `Arc<T>` from `get()` so the caller shares ownership of the
/// registered value.
///
/// # Thread safety
///
/// Uses `Mutex<HashMap<String, Arc<T>>>` internally. All methods are safe
/// to call from multiple threads.
pub struct NamedRegistry<T: ?Sized + Send + Sync + 'static> {
    map: Mutex<HashMap<String, Arc<T>>>,
}

impl<T: ?Sized + Send + Sync + 'static> NamedRegistry<T> {
    /// Create an empty registry.
    pub fn new() -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
        }
    }

    /// Register `value` under `name`.
    ///
    /// Returns `Err(RegistryError::AlreadyRegistered)` if `name` is already
    /// taken. The existing value is preserved.
    ///
    /// D-M5 fix: the previous implementation did `map.insert(name, value)`
    /// and then returned `Err` if `insert` reported the key existed. That
    /// silently overwrote the existing value. Callers who checked the
    /// `Err` and queried `get` would receive the *new* (rejected) value,
    /// not the original. The fix is check-then-insert under the held
    /// lock: if the key is present, return `Err` and do not touch the
    /// map; otherwise insert.
    pub fn register(&self, name: impl Into<String>, value: Arc<T>) -> Result<(), RegistryError> {
        let name = name.into();
        let mut map = self
            .map
            .lock()
            .expect("registry mutex poisoned: another thread panicked while holding this lock"); // allow-unwrap
        if map.contains_key(&name) {
            return Err(RegistryError::AlreadyRegistered(name));
        }
        map.insert(name, value);
        Ok(())
    }

    /// Register or replace `value` under `name`.
    ///
    /// Returns the previous value if `name` was already registered, or `None`
    /// if this is the first registration under this name.
    pub fn register_or_replace(&self, name: impl Into<String>, value: Arc<T>) -> Option<Arc<T>> {
        let name = name.into();
        let mut map = self
            .map
            .lock()
            .expect("registry mutex poisoned: another thread panicked while holding this lock"); // allow-unwrap
        map.insert(name, value)
    }

    /// Retrieve a registered value by name.
    pub fn get(&self, name: &str) -> Option<Arc<T>> {
        self.map
            .lock()
            .expect("registry mutex poisoned: another thread panicked while holding this lock") // allow-unwrap
            .get(name)
            .cloned()
    }

    /// Number of registered values.
    pub fn len(&self) -> usize {
        self.map
            .lock()
            .expect("registry mutex poisoned: another thread panicked while holding this lock") // allow-unwrap
            .len()
    }

    /// Whether the registry holds no values.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<T: ?Sized + Send + Sync + 'static> Default for NamedRegistry<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// An idempotent repository object together with its host requirements.
///
/// The entry is the declaration carrier: the requirements describe the
/// repository object they are registered with, so replacing or duplicating a
/// name can never split a claim from its object.
pub(crate) struct IdempotentRepositoryEntry {
    pub(crate) repository: Arc<dyn IdempotentRepository>,
    pub(crate) requirements: HostRequirements,
}

impl IdempotentRepositoryEntry {
    /// Wrap a repository without a declaration (`Unknown`).
    pub(crate) fn unknown(repository: Arc<dyn IdempotentRepository>) -> Self {
        Self {
            repository,
            requirements: HostRequirements::unknown(),
        }
    }

    /// Wrap a repository with its declared host requirements.
    pub(crate) fn classified(
        repository: Arc<dyn IdempotentRepository>,
        requirements: HostRequirements,
    ) -> Self {
        Self {
            repository,
            requirements,
        }
    }
}

/// Convenience alias for the idempotent repository registry.
pub(crate) type IdempotentRegistry = NamedRegistry<IdempotentRepositoryEntry>;

/// Shareable handle to the idempotent repository registry.
///
/// `Arc<IdempotentRegistry>` is shared between `CamelContext` (which owns the
/// user-facing `register_idempotent_repository` API) and `DefaultRouteController`
/// (which needs read access during step compilation to resolve
/// `idempotent_consumer` repository names). The registry has internal Mutex
/// protection so concurrent reads/writes from both sides are safe.
pub(crate) type SharedIdempotentRegistry = Arc<IdempotentRegistry>;

impl NamedRegistry<IdempotentRepositoryEntry> {
    /// Retrieve the registered repository object by name.
    pub(crate) fn repository(&self, name: &str) -> Option<Arc<dyn IdempotentRepository>> {
        self.get(name).map(|entry| Arc::clone(&entry.repository))
    }

    /// Retrieve the declared host requirements for `name`.
    ///
    /// Returns [`HostRequirements::Unknown`] when the name is absent.
    pub(crate) fn declared_requirements(&self, name: &str) -> HostRequirements {
        match self.get(name) {
            Some(entry) => entry.requirements.clone(),
            None => HostRequirements::unknown(),
        }
    }

    /// Register `repository` with its `requirements` under `name`.
    ///
    /// Same check-then-insert contract as [`NamedRegistry::register`]: a
    /// [`RegistryError::AlreadyRegistered`] error leaves the map untouched.
    pub(crate) fn register_classified(
        &self,
        name: impl Into<String>,
        repository: Arc<dyn IdempotentRepository>,
        requirements: HostRequirements,
    ) -> Result<(), RegistryError> {
        self.register(
            name,
            Arc::new(IdempotentRepositoryEntry::classified(
                repository,
                requirements,
            )),
        )
    }
}

/// Convenience alias for the claim check repository registry.
pub(crate) type ClaimCheckRegistry = NamedRegistry<dyn camel_api::ClaimCheckRepository>;

/// Shareable handle to the claim check repository registry.
///
/// Mirrors `SharedIdempotentRegistry` — shared between `CamelContext` and
/// `DefaultRouteController` for step-compile-time repository resolution.
pub(crate) type SharedClaimCheckRegistry = Arc<ClaimCheckRegistry>;

/// Convenience alias for the cache repository registry.
pub(crate) type CacheRegistry = NamedRegistry<dyn camel_api::CacheRepository>;

/// Shareable handle to the cache repository registry.
///
/// Shared between `CamelContext` (which owns the user-facing
/// `register_cache_repository` / `replace_cache_repository` API) and
/// any consumer that needs read access during step compilation.
pub(crate) type SharedCacheRegistry = Arc<CacheRegistry>;

/// Registry of [`camel_api::TransactionManager`] ports, keyed by datasource name.
///
/// Bundle boot registers one manager per catalog datasource (sqltrans-exec
/// step 9); absent catalog (tests, embedded callers) resolves empty and load
/// validation fails closed with `ManagerMissing`.
pub type TransactionManagerRegistry = NamedRegistry<dyn camel_api::TransactionManager>;

/// Resolve the [`camel_api::TransactionManager`] registered for `datasource`.
///
/// Fails closed with [`camel_api::TransactionError::ManagerMissing`] naming the
/// datasource when no manager is registered. There is no fallback to another
/// datasource and no `None` return: a missing manager is always an error.
pub fn resolve_transaction_manager(
    registry: &TransactionManagerRegistry,
    datasource: &str,
) -> Result<Arc<dyn camel_api::TransactionManager>, camel_api::TransactionError> {
    registry
        .get(datasource)
        .ok_or_else(|| camel_api::TransactionError::ManagerMissing {
            datasource: datasource.to_owned(),
        })
}

/// Shared test-only doubles.
///
/// `FakeTransactionManager` is used by both the registry and `RuntimeBus`
/// suites: it models the registry/walk manager, whose `open_session` panics by
/// design because the dark registry/walk slice never opens a session.
/// `FakeTransactionSession` and `FixedSessionManager` model a session-opening
/// manager that always hands out the same session `Arc`, so identity-sensitive
/// compile/runtime suites can share one pair.
#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Minimal `TransactionManager` test double shared by the registry and
    /// `RuntimeBus` suites. Opening a session is deliberately unimplemented:
    /// the dark slice exercises registry resolution only, never session
    /// lifecycle.
    pub(crate) struct FakeTransactionManager {
        datasource: String,
    }

    impl FakeTransactionManager {
        pub(crate) fn new(datasource: impl Into<String>) -> Self {
            Self {
                datasource: datasource.into(),
            }
        }
    }

    impl camel_api::TransactionManager for FakeTransactionManager {
        fn datasource(&self) -> &str {
            &self.datasource
        }

        fn open_session(&self) -> camel_api::transaction::OpenSessionFuture<'_> {
            panic!("the registry slice must never open a transaction session")
        }

        fn acquire_deadline(&self) -> std::time::Duration {
            std::time::Duration::from_secs(5)
        }
    }

    /// Minimal `TransactionSession` test double: Active and committable, so a
    /// block finalizes through the commit path and the body observes the
    /// binding. The rollback flag is live but starts clear.
    pub(crate) struct FakeTransactionSession {
        datasource: String,
        rollback_only: AtomicBool,
    }

    impl FakeTransactionSession {
        pub(crate) fn new(datasource: impl Into<String>) -> Self {
            Self {
                datasource: datasource.into(),
                rollback_only: AtomicBool::new(false),
            }
        }
    }

    impl camel_api::transaction::TransactionSession for FakeTransactionSession {
        fn datasource(&self) -> &str {
            &self.datasource
        }

        fn state(&self) -> camel_api::TransactionState {
            camel_api::TransactionState::Active
        }

        fn begin(&self) -> camel_api::transaction::BeginFuture<'_> {
            Box::pin(std::future::ready(Ok(())))
        }

        fn set_rollback_only(&self) {
            self.rollback_only.store(true, Ordering::Relaxed);
        }

        fn is_rollback_only(&self) -> bool {
            self.rollback_only.load(Ordering::Relaxed)
        }

        fn commit(&self) -> camel_api::transaction::FinalizeFuture<'_> {
            Box::pin(std::future::ready(Ok(
                camel_api::transaction::TransactionOutcome::Committed,
            )))
        }

        fn rollback(&self) -> camel_api::transaction::FinalizeFuture<'_> {
            Box::pin(std::future::ready(Ok(
                camel_api::transaction::TransactionOutcome::RolledBack,
            )))
        }
    }

    /// Manager that always opens the SAME session `Arc` — identity-sensitive
    /// suites compare pointers, so identity is the assertion. It keeps its own
    /// `datasource` copy because it cannot borrow through the `Arc` in
    /// `datasource()`.
    pub(crate) struct FixedSessionManager {
        datasource: String,
        session: Arc<dyn camel_api::transaction::TransactionSession>,
    }

    impl FixedSessionManager {
        pub(crate) fn new(session: Arc<dyn camel_api::transaction::TransactionSession>) -> Self {
            Self {
                datasource: session.datasource().to_owned(),
                session,
            }
        }
    }

    impl camel_api::TransactionManager for FixedSessionManager {
        fn datasource(&self) -> &str {
            &self.datasource
        }

        fn open_session(&self) -> camel_api::transaction::OpenSessionFuture<'_> {
            let session = Arc::clone(&self.session);
            Box::pin(std::future::ready(Ok(session)))
        }

        fn acquire_deadline(&self) -> std::time::Duration {
            std::time::Duration::from_secs(5)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camel_api::{
        CamelError, ClaimOutcome, CommitOutcome, HostCapability, HostRequirements,
        IdempotentRepository, ReleaseOutcome, ReservationToken, TakeOverOutcome,
    };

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

    #[async_trait::async_trait]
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

    #[test]
    fn plain_registration_records_unknown_requirements() {
        let registry = IdempotentRegistry::new();
        let repo: Arc<dyn IdempotentRepository> = Arc::new(RecordingRepo::new("store"));
        registry
            .register(
                "store",
                Arc::new(IdempotentRepositoryEntry::unknown(Arc::clone(&repo))),
            )
            .expect("first plain registration must succeed");

        assert_eq!(
            registry.declared_requirements("store"),
            HostRequirements::Unknown,
            "plain registration must record unknown requirements"
        );
        let resolved = registry
            .repository("store")
            .expect("plain registration must be retrievable");
        assert!(
            Arc::ptr_eq(&resolved, &repo),
            "repository lookup must return the registered object"
        );
    }

    #[test]
    fn classified_registration_records_declared_requirements() {
        let registry = IdempotentRegistry::new();
        let repo: Arc<dyn IdempotentRepository> = Arc::new(RecordingRepo::new("store"));
        let declared =
            HostRequirements::of([HostCapability::MonotonicClock, HostCapability::SharedState]);
        registry
            .register_classified("store", repo, declared.clone())
            .expect("classified registration must succeed");

        assert_eq!(registry.declared_requirements("store"), declared);
    }

    #[test]
    fn duplicate_registration_preserves_original_object_and_declaration() {
        let registry = IdempotentRegistry::new();
        let first: Arc<dyn IdempotentRepository> = Arc::new(RecordingRepo::new("first"));
        let second: Arc<dyn IdempotentRepository> = Arc::new(RecordingRepo::new("second"));
        let declared =
            HostRequirements::of([HostCapability::MonotonicClock, HostCapability::SharedState]);
        registry
            .register_classified("store", Arc::clone(&first), declared.clone())
            .expect("first classified registration must succeed");

        let err = registry
            .register_classified(
                "store",
                second,
                HostRequirements::of([HostCapability::WallClock]),
            )
            .expect_err("duplicate registration must fail");
        assert!(
            matches!(&err, RegistryError::AlreadyRegistered(name) if name == "store"),
            "expected AlreadyRegistered('store'), got {err:?}"
        );
        assert_eq!(
            registry.declared_requirements("store"),
            declared,
            "duplicate registration must keep the first declaration"
        );
        let resolved = registry
            .repository("store")
            .expect("original registration must stay retrievable");
        assert!(
            Arc::ptr_eq(&resolved, &first),
            "duplicate registration must keep the first object"
        );
    }

    #[test]
    fn register_then_get() {
        let registry: NamedRegistry<str> = NamedRegistry::new();
        registry.register("hello", Arc::from("world")).unwrap();
        let got = registry.get("hello");
        assert!(got.is_some());
        assert_eq!(*got.unwrap(), *"world");
    }

    #[test]
    fn get_missing_returns_none() {
        let registry: NamedRegistry<str> = NamedRegistry::new();
        assert!(registry.get("nonexistent").is_none());
    }

    #[test]
    fn duplicate_register_fails() {
        let registry: NamedRegistry<str> = NamedRegistry::new();
        registry.register("key1", Arc::from("first")).unwrap();
        let err = registry.register("key1", Arc::from("second")).unwrap_err();
        assert!(
            matches!(&err, RegistryError::AlreadyRegistered(name) if name == "key1"),
            "expected AlreadyRegistered('key1'), got {err:?}"
        );
        // D-M5 fix: check-then-insert. The existing value is preserved on
        // Err. The pre-fix code did `map.insert` (overwriting) then
        // returned Err, leaving the new value in place. Callers trusting
        // the error kept the wrong repository silently.
        let val = registry.get("key1").unwrap();
        assert_eq!(*val, *"first");
    }

    #[test]
    fn register_or_replace_inserts_and_returns_previous() {
        let registry: NamedRegistry<str> = NamedRegistry::new();
        // First insert — no previous value
        assert!(
            registry
                .register_or_replace("key1", Arc::from("first"))
                .is_none()
        );
        assert_eq!(*registry.get("key1").unwrap(), *"first");
        // Replace — previous value returned, new value stored
        let prev = registry.register_or_replace("key1", Arc::from("second"));
        assert!(prev.is_some());
        assert_eq!(*prev.unwrap(), *"first");
        assert_eq!(*registry.get("key1").unwrap(), *"second");
        // Replace again
        let prev = registry.register_or_replace("key1", Arc::from("third"));
        assert!(prev.is_some());
        assert_eq!(*prev.unwrap(), *"second");
        assert_eq!(*registry.get("key1").unwrap(), *"third");
    }

    use super::test_support::FakeTransactionManager;

    #[test]
    fn registry_missing_manager_fails_closed() {
        let registry = TransactionManagerRegistry::new();
        let err = resolve_transaction_manager(&registry, "pg")
            .err()
            .expect("an empty registry must not resolve a manager");
        assert!(
            matches!(
                &err,
                camel_api::TransactionError::ManagerMissing { datasource } if datasource == "pg"
            ),
            "expected ManagerMissing('pg'), got {err:?}"
        );
    }

    #[test]
    fn registry_round_trip_with_fake_manager() {
        let registry = TransactionManagerRegistry::new();
        let manager: Arc<dyn camel_api::TransactionManager> =
            Arc::new(FakeTransactionManager::new("pg"));
        registry.register("pg", manager).expect("register manager");

        let resolved =
            resolve_transaction_manager(&registry, "pg").expect("registered manager must resolve");
        assert_eq!(resolved.datasource(), "pg");
    }
}
