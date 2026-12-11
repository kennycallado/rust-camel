//! Cross-backend conformance suite for the fenced reservation contract.
//!
//! Test-only: the module compiles under the `test-support` feature and is
//! never part of a production build. Memory and redb run it from the lane
//! tests at the bottom of this file; Redis runs it from `camel-test` against
//! a live container.
//!
//! Every case runs on a fresh key and asserts one observable rule of
//! [`camel_api::IdempotentRepository`]. Expiry is injected, never slept on:
//! the caller supplies an `expire_claim(key)` future that advances whatever
//! clock drives the backend (memory/redb) or deletes the key outright
//! (Redis).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use camel_api::{
    CamelError, ClaimOutcome, CommitOutcome, IdempotentRepository, ReleaseOutcome,
    ReservationToken, TakeOverOutcome,
};

/// Standard reservation TTL for every conformance case.
const TTL: Duration = Duration::from_secs(60);

/// Caller-supplied stand-in for server-side expiry: after the future
/// resolves, `key`'s live claim MUST be treated as absent by every
/// operation.
pub type ExpireClaim = Arc<dyn Fn(&str) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Run every fenced-reservation conformance case against `repo`.
///
/// `expire_claim` makes the claim on a key expire, so the suite never waits
/// on wall-clock time.
/// A violated rule panics with the case number and the failed rule, so a
/// failing lane test names the backend rule that broke.
pub async fn run_idempotent_reservation_conformance(
    repo: Arc<dyn IdempotentRepository>,
    expire_claim: ExpireClaim,
) {
    let repo: &dyn IdempotentRepository = repo.as_ref();

    run_case(
        "1: claim absent then held",
        case_01_claim_absent_then_held(repo),
    )
    .await;
    run_case(
        "2: commit by non-owner then owner",
        case_02_commit_by_non_owner_then_owner(repo),
    )
    .await;
    run_case(
        "3: release by non-owner",
        case_03_release_by_non_owner(repo),
    )
    .await;
    run_case("4: release by owner", case_04_release_by_owner(repo)).await;
    run_case(
        "5: fenced operations on a committed key",
        case_05_committed_key(repo),
    )
    .await;
    run_case("6: takeover fences the old owner", case_06_takeover(repo)).await;
    run_case(
        "7: successor commits before the old owner writes",
        case_07_successor_commits_first(repo),
    )
    .await;
    run_case("8: late claim after takeover", case_08_late_claim(repo)).await;
    run_case(
        "9: takeover on wrong, absent, and committed keys",
        case_09_takeover_edge_states(repo),
    )
    .await;
    run_case(
        "10: add over a live claim",
        case_10_add_over_live_claim(repo),
    )
    .await;
    run_case(
        "11: expired claim loses its lease",
        case_11_expired_claim_loses_lease(repo, &expire_claim),
    )
    .await;
    run_case(
        "12: add over an expired claim",
        case_12_add_over_expired_claim(repo, &expire_claim),
    )
    .await;
    run_case("13: remove deletes a claim", case_13_remove_claim(repo)).await;
    run_case("14: concurrent claims", case_14_concurrent_claims(repo)).await;
    run_case("15: invalid TTL is rejected", case_15_invalid_ttl(repo)).await;
}

/// Panic with the case label when a backend call fails with `Err` (contract
/// C1: a failed operation is never reported as an outcome).
async fn run_case<F>(label: &str, case: F)
where
    F: Future<Output = Result<(), CamelError>>,
{
    if let Err(err) = case.await {
        panic!("idempotent reservation conformance case {label} failed: {err}");
    }
}

fn token(value: &str) -> ReservationToken {
    ReservationToken::new(value)
        .unwrap_or_else(|err| panic!("token {value:?} must be valid: {err}"))
}

fn tok_a() -> ReservationToken {
    token("token-a")
}

fn tok_b() -> ReservationToken {
    token("token-b")
}

fn tok_c() -> ReservationToken {
    token("token-c")
}

/// Case 1: an absent key is claimable, and the loser is told who holds it.
async fn case_01_claim_absent_then_held(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let key = "conf/case-01";

    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 1: the first claim on an absent key must win"
    );
    assert!(
        !repo.contains(key).await?,
        "case 1: a live claim must not report as committed"
    );
    match repo.claim(key, &tok_b(), TTL).await? {
        ClaimOutcome::HeldBy(holder) => assert_eq!(
            holder,
            tok_a(),
            "case 1: the second claimant must be told the owner is token-a"
        ),
        other => panic!("case 1: the second claim must report HeldBy(token-a), got {other:?}"),
    }
    Ok(())
}

/// Case 2: only the owner can commit.
async fn case_02_commit_by_non_owner_then_owner(
    repo: &dyn IdempotentRepository,
) -> Result<(), CamelError> {
    let key = "conf/case-02";

    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 2: claim must win on an absent key"
    );
    assert_eq!(
        repo.commit(key, &tok_b()).await?,
        CommitOutcome::LostLease,
        "case 2: a non-owner commit must lose the lease"
    );
    assert_eq!(
        repo.commit(key, &tok_a()).await?,
        CommitOutcome::Committed,
        "case 2: the owner commit must succeed after the rejected non-owner commit"
    );
    assert!(
        repo.contains(key).await?,
        "case 2: a committed key must report as committed"
    );
    Ok(())
}

/// Case 3: a non-owner cannot release the claim away from its owner.
async fn case_03_release_by_non_owner(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let key = "conf/case-03";

    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 3: claim must win on an absent key"
    );
    assert_eq!(
        repo.release(key, &tok_b()).await?,
        ReleaseOutcome::NotHeld,
        "case 3: a non-owner release must report NotHeld"
    );
    assert_eq!(
        repo.commit(key, &tok_a()).await?,
        CommitOutcome::Committed,
        "case 3: the owner must still hold the claim after a rejected non-owner release"
    );
    Ok(())
}

/// Case 4: releasing the owner's claim frees the key for a new claim.
async fn case_04_release_by_owner(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let key = "conf/case-04";

    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 4: claim must win on an absent key"
    );
    assert_eq!(
        repo.release(key, &tok_a()).await?,
        ReleaseOutcome::Released,
        "case 4: the owner release must report Released"
    );
    assert_eq!(
        repo.claim(key, &tok_b(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 4: a fresh claim must win after the owner released"
    );
    Ok(())
}

/// Case 5: a committed key rejects claims and releases.
async fn case_05_committed_key(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let key = "conf/case-05";

    assert!(
        repo.add(key).await?,
        "case 5: add must insert an absent key"
    );
    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Committed,
        "case 5: a claim over a committed key must report Committed"
    );
    assert_eq!(
        repo.release(key, &tok_b()).await?,
        ReleaseOutcome::NotHeld,
        "case 5: a release over a committed key must report NotHeld"
    );
    assert!(
        repo.contains(key).await?,
        "case 5: the committed key must survive a rejected claim and release"
    );
    Ok(())
}

/// Case 6: takeover fences the old owner out of every later write.
async fn case_06_takeover(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let key = "conf/case-06";

    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 6: claim must win on an absent key"
    );
    assert_eq!(
        repo.take_over(key, &tok_a(), &tok_b(), TTL).await?,
        TakeOverOutcome::TakenOver,
        "case 6: the successor must take over the live claim"
    );
    assert_eq!(
        repo.commit(key, &tok_a()).await?,
        CommitOutcome::LostLease,
        "case 6: the old owner must not commit after takeover"
    );
    assert_eq!(
        repo.release(key, &tok_a()).await?,
        ReleaseOutcome::NotHeld,
        "case 6: the old owner must not release after takeover"
    );
    assert_eq!(
        repo.commit(key, &tok_b()).await?,
        CommitOutcome::Committed,
        "case 6: the successor must commit after the old owner's rejected writes"
    );
    Ok(())
}

/// Case 7: the successor commits first; the old owner's write is fenced and
/// its retry observes the committed key.
async fn case_07_successor_commits_first(
    repo: &dyn IdempotentRepository,
) -> Result<(), CamelError> {
    let key = "conf/case-07";

    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 7: claim must win on an absent key"
    );
    assert_eq!(
        repo.take_over(key, &tok_a(), &tok_b(), TTL).await?,
        TakeOverOutcome::TakenOver,
        "case 7: the successor must take over the live claim"
    );
    assert_eq!(
        repo.commit(key, &tok_b()).await?,
        CommitOutcome::Committed,
        "case 7: the successor must commit first"
    );
    assert_eq!(
        repo.commit(key, &tok_a()).await?,
        CommitOutcome::LostLease,
        "case 7: the old owner must not commit a key the successor committed"
    );
    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Committed,
        "case 7: a claim retry over the committed key must report Committed"
    );
    Ok(())
}

/// Case 8: a late claim by the fenced old owner sees the successor.
async fn case_08_late_claim(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let key = "conf/case-08";

    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 8: claim must win on an absent key"
    );
    assert_eq!(
        repo.take_over(key, &tok_a(), &tok_b(), TTL).await?,
        TakeOverOutcome::TakenOver,
        "case 8: the successor must take over the live claim"
    );
    match repo.claim(key, &tok_a(), TTL).await? {
        ClaimOutcome::HeldBy(holder) => assert_eq!(
            holder,
            tok_b(),
            "case 8: the late claimant must be told the successor holds the key"
        ),
        other => panic!("case 8: a late claim must report HeldBy(token-b), got {other:?}"),
    }
    Ok(())
}

/// Case 9: takeover reports the current state when it cannot proceed.
async fn case_09_takeover_edge_states(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let held = "conf/case-09-held";
    assert_eq!(
        repo.claim(held, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 9: claim must win on an absent key"
    );
    match repo.take_over(held, &tok_b(), &tok_c(), TTL).await? {
        TakeOverOutcome::HeldBy(holder) => assert_eq!(
            holder,
            tok_a(),
            "case 9: a takeover with the wrong old token must name the real holder"
        ),
        other => panic!(
            "case 9: a takeover with the wrong old token must report HeldBy(token-a), got {other:?}"
        ),
    }

    assert_eq!(
        repo.take_over("conf/case-09-absent", &tok_a(), &tok_b(), TTL)
            .await?,
        TakeOverOutcome::Absent,
        "case 9: a takeover of an absent key must report Absent"
    );

    let committed = "conf/case-09-committed";
    assert!(
        repo.add(committed).await?,
        "case 9: add must insert an absent key"
    );
    assert_eq!(
        repo.take_over(committed, &tok_a(), &tok_b(), TTL).await?,
        TakeOverOutcome::Committed,
        "case 9: a takeover of a committed key must report Committed"
    );
    Ok(())
}

/// Case 10: `add` never displaces a live claim.
async fn case_10_add_over_live_claim(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let key = "conf/case-10";

    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 10: claim must win on an absent key"
    );
    assert!(
        !repo.add(key).await?,
        "case 10: add must not displace a live claim"
    );
    assert_eq!(
        repo.commit(key, &tok_a()).await?,
        CommitOutcome::Committed,
        "case 10: the owner must still commit after the rejected add"
    );
    Ok(())
}

/// Case 11: an expired claim is absent to its old owner.
async fn case_11_expired_claim_loses_lease(
    repo: &dyn IdempotentRepository,
    expire_claim: &ExpireClaim,
) -> Result<(), CamelError> {
    let key = "conf/case-11";

    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 11: claim must win on an absent key"
    );
    expire_claim(key).await;
    assert_eq!(
        repo.commit(key, &tok_a()).await?,
        CommitOutcome::LostLease,
        "case 11: the owner must lose the lease once the claim expired"
    );
    assert_eq!(
        repo.claim(key, &tok_b(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 11: an expired claim must be claimable by a new owner"
    );
    Ok(())
}

/// Case 12: an expired claim is absent to `add`.
async fn case_12_add_over_expired_claim(
    repo: &dyn IdempotentRepository,
    expire_claim: &ExpireClaim,
) -> Result<(), CamelError> {
    let key = "conf/case-12";

    assert_eq!(
        repo.claim(key, &tok_c(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 12: claim must win on an absent key"
    );
    expire_claim(key).await;
    assert!(
        repo.add(key).await?,
        "case 12: add must insert over an expired claim"
    );
    assert!(
        repo.contains(key).await?,
        "case 12: the added key must report as committed"
    );
    Ok(())
}

/// Case 13: `remove` deletes a claim in one shot.
async fn case_13_remove_claim(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let key = "conf/case-13";

    assert_eq!(
        repo.claim(key, &tok_a(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 13: claim must win on an absent key"
    );
    repo.remove(key).await?;
    assert!(
        !repo.contains(key).await?,
        "case 13: a removed claim must not report as committed"
    );
    assert_eq!(
        repo.claim(key, &tok_b(), TTL).await?,
        ClaimOutcome::Claimed,
        "case 13: remove must delete the claim so a fresh claim wins"
    );
    Ok(())
}

/// Case 14: concurrent claims have exactly one winner.
async fn case_14_concurrent_claims(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let key = "conf/case-14";
    let a = tok_a();
    let b = tok_b();

    let (first, second) = tokio::join!(repo.claim(key, &a, TTL), repo.claim(key, &b, TTL));
    match (first?, second?) {
        (ClaimOutcome::Claimed, ClaimOutcome::HeldBy(holder)) => assert_eq!(
            holder,
            tok_a(),
            "case 14: the losing claim must be told token-a won"
        ),
        (ClaimOutcome::HeldBy(holder), ClaimOutcome::Claimed) => assert_eq!(
            holder,
            tok_b(),
            "case 14: the losing claim must be told token-b won"
        ),
        (first, second) => {
            panic!("case 14: exactly one concurrent claim must win, got {first:?} and {second:?}")
        }
    }
    Ok(())
}

/// Case 15: invalid TTLs are rejected before any write.
async fn case_15_invalid_ttl(repo: &dyn IdempotentRepository) -> Result<(), CamelError> {
    let key = "conf/case-15";

    for ttl in [Duration::ZERO, Duration::from_micros(500)] {
        let err = repo
            .claim(key, &tok_a(), ttl)
            .await
            .expect_err("case 15: an invalid TTL must be rejected");
        assert!(
            matches!(err, CamelError::Config(_)),
            "case 15: ttl {ttl:?} must yield CamelError::Config, got {err:?}"
        );
    }
    Ok(())
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use std::sync::Mutex;
    use std::time::{Instant, SystemTime};

    use crate::JournalDurability;
    use crate::idempotent::memory_repository::MemoryIdempotentRepository;
    use crate::idempotent::redb_repository::RedbIdempotentRepository;

    use super::*;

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
