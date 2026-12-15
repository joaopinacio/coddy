use std::collections::HashSet;
use std::sync::Arc;

use jobs::domain::{ClaimedJob, DedupKey, Disposition, Enqueued, JobId, JobKind, JobState, NewJob};
use jobs::ports::{JobQueue, QueueError};
use jobs_postgres::PgJobQueue;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};

fn t0() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::days(20_000)
}

fn lease() -> Duration {
    Duration::minutes(1)
}

fn kind() -> JobKind {
    JobKind::new("review")
}

fn job(key: &str) -> NewJob {
    NewJob::new(
        kind(),
        DedupKey::new(key),
        serde_json::json!({ "key": key }),
    )
}

fn limited(key: &str, attempts: u32) -> NewJob {
    job(key).with_max_attempts(attempts.try_into().unwrap())
}

async fn enqueue(queue: &PgJobQueue, new: NewJob) -> JobId {
    queue.enqueue(new, t0()).await.unwrap().id()
}

async fn claim(queue: &PgJobQueue, now: OffsetDateTime) -> Option<ClaimedJob> {
    queue.claim(&[kind()], now, lease()).await.unwrap()
}

async fn state(queue: &PgJobQueue, id: JobId) -> JobState {
    queue.find(id).await.unwrap().unwrap().state
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_duplicate_dedup_key_enqueues_once(pool: PgPool) {
    let queue = PgJobQueue::new(pool.clone());

    let first = queue.enqueue(job("pr-1@abc"), t0()).await.unwrap();
    let second = queue.enqueue(job("pr-1@abc"), t0()).await.unwrap();

    assert!(matches!(first, Enqueued::Created(_)));
    assert_eq!(second, Enqueued::Duplicate(first.id()));
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_enqueues_of_one_key_create_one_job(pool: PgPool) {
    let queue = Arc::new(PgJobQueue::new(pool.clone()));

    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let queue = Arc::clone(&queue);
        tasks.spawn(async move { queue.enqueue(job("pr-1@abc"), t0()).await.unwrap() });
    }
    let mut created = 0;
    let mut ids = HashSet::new();
    while let Some(outcome) = tasks.join_next().await {
        let outcome = outcome.unwrap();
        created += usize::from(matches!(outcome, Enqueued::Created(_)));
        ids.insert(outcome.id());
    }

    assert_eq!(created, 1);
    assert_eq!(ids.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_same_key_under_another_kind_is_a_different_job(pool: PgPool) {
    let queue = PgJobQueue::new(pool);

    let review = queue.enqueue(job("repo"), t0()).await.unwrap();
    let clone = queue
        .enqueue(
            NewJob::new(
                JobKind::new("clone"),
                DedupKey::new("repo"),
                serde_json::json!({}),
            ),
            t0(),
        )
        .await
        .unwrap();

    assert!(matches!(review, Enqueued::Created(_)));
    assert!(matches!(clone, Enqueued::Created(_)));
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_workers_never_claim_the_same_job(pool: PgPool) {
    let queue = Arc::new(PgJobQueue::new(pool));
    let total = 24;
    for n in 0..total {
        enqueue(&queue, job(&format!("pr-{n}"))).await;
    }

    let mut workers = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let queue = Arc::clone(&queue);
        workers.spawn(async move {
            let mut mine = Vec::new();
            while let Some(claimed) = claim(&queue, t0()).await {
                mine.push(claimed.id);
            }
            mine
        });
    }
    let mut claimed = Vec::new();
    while let Some(mine) = workers.join_next().await {
        claimed.extend(mine.unwrap());
    }

    let unique: HashSet<_> = claimed.iter().copied().collect();
    assert_eq!(claimed.len(), total, "every job is claimed");
    assert_eq!(unique.len(), total, "no job is claimed twice");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_job_claimed_by_many_workers_at_once_goes_to_one(pool: PgPool) {
    let queue = Arc::new(PgJobQueue::new(pool));
    enqueue(&queue, job("pr-1@abc")).await;

    let mut workers = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let queue = Arc::clone(&queue);
        workers.spawn(async move { claim(&queue, t0()).await });
    }
    let mut winners = 0;
    while let Some(result) = workers.join_next().await {
        winners += usize::from(result.unwrap().is_some());
    }

    assert_eq!(winners, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_expired_lease_is_reclaimed(pool: PgPool) {
    let queue = PgJobQueue::new(pool);
    let id = enqueue(&queue, job("pr-1@abc")).await;
    let first = claim(&queue, t0()).await.unwrap();

    let during = claim(&queue, t0() + Duration::seconds(30)).await;
    let after = claim(&queue, t0() + Duration::seconds(61)).await.unwrap();

    assert!(during.is_none(), "a live lease is not reclaimed");
    assert_eq!(after.id, id);
    assert_eq!(first.attempt, 1);
    assert_eq!(after.attempt, 2);
    assert_eq!(
        state(&queue, id).await,
        JobState::Running {
            lease_expires_at: t0() + Duration::seconds(121)
        }
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_previous_holder_cannot_settle_a_reclaimed_job(pool: PgPool) {
    let queue = PgJobQueue::new(pool);
    enqueue(&queue, job("pr-1@abc")).await;
    let stale = claim(&queue, t0()).await.unwrap();
    let current = claim(&queue, t0() + Duration::seconds(61)).await.unwrap();

    let late = queue.complete(&stale).await;
    let on_time = queue.complete(&current).await;

    assert!(matches!(late, Err(QueueError::LeaseLost)));
    assert!(on_time.is_ok());
    assert_eq!(state(&queue, current.id).await, JobState::Succeeded);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_completed_job_is_not_claimed_again(pool: PgPool) {
    let queue = PgJobQueue::new(pool);
    enqueue(&queue, job("pr-1@abc")).await;
    let claimed = claim(&queue, t0()).await.unwrap();

    queue.complete(&claimed).await.unwrap();

    assert!(claim(&queue, t0() + Duration::days(1)).await.is_none());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_retried_job_waits_for_its_run_time(pool: PgPool) {
    let queue = PgJobQueue::new(pool);
    let id = enqueue(&queue, job("pr-1@abc")).await;
    let claimed = claim(&queue, t0()).await.unwrap();
    let run_at = t0() + Duration::seconds(90);

    queue
        .fail(&claimed, Disposition::Retry { run_at }, "upstream down")
        .await
        .unwrap();

    assert_eq!(state(&queue, id).await, JobState::Queued { run_at });
    assert!(claim(&queue, run_at - Duration::seconds(1)).await.is_none());
    let again = claim(&queue, run_at).await.unwrap();
    assert_eq!(again.attempt, 2);
    let stored = queue.find(id).await.unwrap().unwrap();
    assert_eq!(stored.last_error.as_deref(), Some("upstream down"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_dead_job_is_never_claimed_again(pool: PgPool) {
    let queue = PgJobQueue::new(pool);
    let id = enqueue(&queue, limited("pr-1@abc", 1)).await;
    let claimed = claim(&queue, t0()).await.unwrap();

    queue
        .fail(&claimed, Disposition::Dead, "gave up")
        .await
        .unwrap();

    assert_eq!(state(&queue, id).await, JobState::Dead);
    assert!(claim(&queue, t0() + Duration::days(1)).await.is_none());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_job_whose_lease_expires_on_its_last_attempt_is_dead_not_rerun(pool: PgPool) {
    let queue = PgJobQueue::new(pool);
    let id = enqueue(&queue, limited("pr-1@abc", 2)).await;
    claim(&queue, t0()).await.unwrap();
    claim(&queue, t0() + Duration::seconds(61)).await.unwrap();

    let third = claim(&queue, t0() + Duration::seconds(200)).await;

    assert!(third.is_none());
    let stored = queue.find(id).await.unwrap().unwrap();
    assert_eq!(stored.state, JobState::Dead);
    assert_eq!(stored.attempt, 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_the_requested_kinds_are_claimed(pool: PgPool) {
    let queue = PgJobQueue::new(pool);
    enqueue(&queue, job("pr-1@abc")).await;

    let other = queue
        .claim(&[JobKind::new("clone")], t0(), lease())
        .await
        .unwrap();

    assert!(other.is_none());
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_payload_survives_a_round_trip(pool: PgPool) {
    let queue = PgJobQueue::new(pool);
    enqueue(&queue, job("pr-1@abc")).await;

    let claimed = claim(&queue, t0()).await.unwrap();

    assert_eq!(claimed.payload, serde_json::json!({ "key": "pr-1@abc" }));
    assert_eq!(claimed.kind, kind());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_job_is_found_by_kind_and_dedup_key(pool: PgPool) {
    let queue = PgJobQueue::new(pool);
    let id = enqueue(&queue, job("pr-1@abc")).await;

    let found = queue
        .find_by_key(&kind(), &DedupKey::new("pr-1@abc"))
        .await
        .unwrap()
        .unwrap();
    let other_key = queue
        .find_by_key(&kind(), &DedupKey::new("pr-2@abc"))
        .await
        .unwrap();
    let other_kind = queue
        .find_by_key(&JobKind::new("poll"), &DedupKey::new("pr-1@abc"))
        .await
        .unwrap();

    assert_eq!(found.id, id);
    assert!(matches!(found.state, JobState::Queued { .. }));
    assert!(other_key.is_none());
    assert!(other_kind.is_none());
}
