//! Spike S5: semaphore resize, queueing, and cancellation semantics.
//!
//! These tests answer what `limits` may rely on: that a permit is released on
//! every exit path including cancellation, that queued waiters cannot exceed the
//! limit, and that a bounded wait fails rather than queueing forever.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::Semaphore;

#[tokio::test]
async fn the_limit_is_never_exceeded_under_concurrency() {
    const LIMIT: usize = 3;
    const TASKS: usize = 40;

    let semaphore = Arc::new(Semaphore::new(LIMIT));
    let current = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::new();
    for _ in 0..TASKS {
        let semaphore = Arc::clone(&semaphore);
        let current = Arc::clone(&current);
        let peak = Arc::clone(&peak);

        handles.push(tokio::spawn(async move {
            let _permit = semaphore.acquire().await.expect("the semaphore is open");
            let now = current.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            tokio::task::yield_now().await;
            current.fetch_sub(1, Ordering::SeqCst);
        }));
    }

    for handle in handles {
        handle.await.expect("no task panics");
    }

    assert!(
        peak.load(Ordering::SeqCst) <= LIMIT,
        "peak concurrency {} exceeded the limit {LIMIT}",
        peak.load(Ordering::SeqCst)
    );
}

#[tokio::test]
async fn a_queued_waiter_proceeds_as_soon_as_a_permit_is_released() {
    let semaphore = Arc::new(Semaphore::new(1));

    let held = semaphore
        .clone()
        .acquire_owned()
        .await
        .expect("first permit");
    assert_eq!(semaphore.available_permits(), 0);

    let waiter = {
        let semaphore = Arc::clone(&semaphore);
        tokio::spawn(async move {
            let _permit = semaphore.acquire_owned().await.expect("waiter permit");
        })
    };

    // The waiter must not have completed while the permit is held.
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!waiter.is_finished(), "the waiter must still be queued");

    drop(held);

    tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .expect("the waiter proceeds after release")
        .expect("the waiter does not panic");
}

#[tokio::test]
async fn a_bounded_wait_fails_instead_of_queueing_forever() {
    let semaphore = Arc::new(Semaphore::new(1));
    let _held = semaphore
        .clone()
        .acquire_owned()
        .await
        .expect("hold the permit");

    let outcome = tokio::time::timeout(Duration::from_millis(50), semaphore.acquire()).await;

    assert!(
        outcome.is_err(),
        "a queue wait must be bounded, otherwise capacity rejection cannot return 503"
    );
    // The timed-out acquisition must not have consumed a permit.
    assert_eq!(
        semaphore.available_permits(),
        0,
        "no permit may leak from a cancelled wait"
    );
}

#[tokio::test]
async fn cancelling_a_holder_releases_its_permit() {
    let semaphore = Arc::new(Semaphore::new(1));

    let holder = {
        let semaphore = Arc::clone(&semaphore);
        tokio::spawn(async move {
            let _permit = semaphore.acquire_owned().await.expect("holder permit");
            // Hold until aborted.
            std::future::pending::<()>().await;
        })
    };

    // Let the task acquire, then cancel it.
    tokio::time::sleep(Duration::from_millis(20)).await;
    holder.abort();
    let _ = holder.await;

    let reacquired = tokio::time::timeout(Duration::from_secs(1), semaphore.acquire()).await;
    assert!(
        reacquired.is_ok(),
        "a cancelled holder must release its permit"
    );
}

#[tokio::test]
async fn permits_can_be_added_at_runtime_without_exceeding_the_new_limit() {
    let semaphore = Arc::new(Semaphore::new(1));
    let a = semaphore
        .clone()
        .acquire_owned()
        .await
        .expect("first permit");

    semaphore.add_permits(2);
    let b = semaphore
        .clone()
        .acquire_owned()
        .await
        .expect("second permit");
    let c = semaphore
        .clone()
        .acquire_owned()
        .await
        .expect("third permit");

    assert_eq!(semaphore.available_permits(), 0);
    drop((a, b, c));
    assert_eq!(semaphore.available_permits(), 3);
}
