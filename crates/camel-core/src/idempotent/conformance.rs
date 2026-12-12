#[cfg(all(test, feature = "test-support"))]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant, SystemTime};

    use camel_api::test_support::{ExpireClaim, run_idempotent_reservation_conformance};

    use crate::JournalDurability;
    use crate::idempotent::memory_repository::MemoryIdempotentRepository;
    use crate::idempotent::redb_repository::RedbIdempotentRepository;

    /// The clock jump used to expire a 60s claim with no wall-clock wait.
    const EXPIRY_JUMP: Duration = Duration::from_secs(3600);

    #[tokio::test]
    async fn memory_conformance_with_injected_clock() {
        let clock = Arc::new(Mutex::new(Instant::now()));
        let reader = Arc::clone(&clock);
        let repo = MemoryIdempotentRepository::new_with_clock(
            "conf",
            1_000,
            Arc::new(move || *reader.lock().expect("clock mutex poisoned")),
        );

        let advance = Arc::clone(&clock);
        let expire_claim: ExpireClaim = Arc::new(move |_key: &str| {
            let advance = Arc::clone(&advance);
            Box::pin(async move {
                *advance.lock().expect("clock mutex poisoned") += EXPIRY_JUMP;
            })
        });

        run_idempotent_reservation_conformance(Arc::new(repo), expire_claim).await;
    }

    #[tokio::test]
    async fn redb_conformance_with_injected_clock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("idempotent.redb");
        let clock = Arc::new(Mutex::new(SystemTime::now()));
        let reader = Arc::clone(&clock);
        let repo = RedbIdempotentRepository::new_with_clock(
            "conf",
            path,
            JournalDurability::Immediate,
            Arc::new(move || *reader.lock().expect("clock mutex poisoned")),
        )
        .await
        .expect("open redb conformance repo");

        let advance = Arc::clone(&clock);
        let expire_claim: ExpireClaim = Arc::new(move |_key: &str| {
            let advance = Arc::clone(&advance);
            Box::pin(async move {
                let mut guard = advance.lock().expect("clock mutex poisoned");
                let advanced = guard
                    .checked_add(EXPIRY_JUMP)
                    .expect("clock jump stays representable");
                *guard = advanced;
            })
        });

        run_idempotent_reservation_conformance(Arc::new(repo), expire_claim).await;
    }
}
