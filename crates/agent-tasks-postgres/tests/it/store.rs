use std::collections::HashSet;
use std::sync::Arc;

use agent_tasks::domain::{
    Claimed, DedupKey, Enqueued, Failure, FailureReason, NewTask, Output, PromptId, RunnerId,
    SnapshotPath, TaskId, TaskState,
};
use agent_tasks::ports::{TaskError, TaskStore};
use agent_tasks_postgres::PgTaskStore;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};

fn t0() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::days(20_000)
}

fn lease() -> Duration {
    Duration::minutes(1)
}

fn runner(name: &str) -> RunnerId {
    RunnerId::parse(name).unwrap()
}

fn task(key: &str) -> NewTask {
    NewTask::new(
        DedupKey::new(key),
        SnapshotPath::parse("/var/lib/coddy/snapshots/octocat+hello+aa+bb").unwrap(),
        PromptId::parse("finder").unwrap(),
        t0() + Duration::hours(1),
    )
}

async fn enqueue(store: &PgTaskStore, new: NewTask) -> TaskId {
    store.enqueue(new, t0()).await.unwrap().id()
}

async fn claim(store: &PgTaskStore, who: &str, now: OffsetDateTime) -> Option<Claimed> {
    store.claim(&runner(who), now, lease()).await.unwrap()
}

async fn state(store: &PgTaskStore, id: TaskId) -> TaskState {
    store.find(id).await.unwrap().unwrap().state
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_duplicate_dedup_key_enqueues_once(pool: PgPool) {
    let store = PgTaskStore::new(pool.clone());

    let first = store.enqueue(task("review-1"), t0()).await.unwrap();
    let second = store.enqueue(task("review-1"), t0()).await.unwrap();

    assert!(matches!(first, Enqueued::Created(_)));
    assert_eq!(second, Enqueued::Duplicate(first.id()));
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_claim_returns_the_oldest_task_and_marks_it_running(pool: PgPool) {
    let store = PgTaskStore::new(pool);
    let first = enqueue(&store, task("one")).await;
    let second = enqueue(&store, task("two")).await;

    let claimed = claim(&store, "runner-a", t0()).await.unwrap();

    assert_eq!(claimed.lease.id, first);
    assert_eq!(claimed.lease.attempt, 1);
    assert_eq!(claimed.prompt_id.as_str(), "finder");
    assert_eq!(
        claimed.snapshot_path.as_path().to_str().unwrap(),
        "/var/lib/coddy/snapshots/octocat+hello+aa+bb"
    );
    assert_eq!(claimed.deadline, t0() + Duration::hours(1));
    assert!(matches!(
        state(&store, first).await,
        TaskState::Running { lease_expires_at, ref runner }
            if lease_expires_at == t0() + lease() && runner.as_str() == "runner-a"
    ));
    assert_eq!(state(&store, second).await, TaskState::Queued);
}

#[sqlx::test(migrations = "../../migrations")]
async fn nothing_to_claim_returns_none(pool: PgPool) {
    let store = PgTaskStore::new(pool);

    assert!(claim(&store, "runner-a", t0()).await.is_none());
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_runners_never_claim_the_same_task(pool: PgPool) {
    let store = Arc::new(PgTaskStore::new(pool));
    for index in 0..20 {
        enqueue(&store, task(&format!("task-{index}"))).await;
    }

    let mut runners = tokio::task::JoinSet::new();
    for index in 0..8 {
        let store = Arc::clone(&store);
        runners.spawn(async move {
            let who = runner(&format!("runner-{index}"));
            let mut mine = Vec::new();
            while let Some(claimed) = store.claim(&who, t0(), lease()).await.unwrap() {
                mine.push(claimed.lease.id);
            }
            mine
        });
    }
    let mut seen = HashSet::new();
    let mut total = 0;
    while let Some(mine) = runners.join_next().await {
        for id in mine.unwrap() {
            total += 1;
            assert!(seen.insert(id), "task {id:?} was claimed twice");
        }
    }

    assert_eq!(total, 20);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_live_lease_is_not_reclaimed_but_an_expired_one_is(pool: PgPool) {
    let store = PgTaskStore::new(pool);
    let id = enqueue(&store, task("one")).await;
    claim(&store, "runner-a", t0()).await.unwrap();

    let while_live = claim(&store, "runner-b", t0() + Duration::seconds(59)).await;
    let after_expiry = claim(&store, "runner-b", t0() + lease()).await.unwrap();

    assert!(while_live.is_none());
    assert_eq!(after_expiry.lease.id, id);
    assert_eq!(after_expiry.lease.attempt, 2);
    assert!(matches!(
        state(&store, id).await,
        TaskState::Running { ref runner, .. } if runner.as_str() == "runner-b"
    ));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_dead_runner_cannot_report_after_its_task_was_reclaimed(pool: PgPool) {
    let store = PgTaskStore::new(pool);
    let id = enqueue(&store, task("one")).await;
    let stale = claim(&store, "runner-a", t0()).await.unwrap();
    let fresh = claim(&store, "runner-b", t0() + lease()).await.unwrap();
    let output = Output::new("late".to_owned()).unwrap();
    let failure = Failure::new(FailureReason::Crashed, "late");

    let result = store.succeed(stale.lease, &output).await;
    let failed = store.fail(stale.lease, &failure).await;
    let beat = store.heartbeat(stale.lease, t0() + lease(), lease()).await;

    assert!(matches!(result, Err(TaskError::LeaseLost)));
    assert!(matches!(failed, Err(TaskError::LeaseLost)));
    assert!(matches!(beat, Err(TaskError::LeaseLost)));
    store.succeed(fresh.lease, &output).await.unwrap();
    assert_eq!(state(&store, id).await, TaskState::Succeeded { output });
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_heartbeat_extends_the_lease(pool: PgPool) {
    let store = PgTaskStore::new(pool);
    let id = enqueue(&store, task("one")).await;
    let held = claim(&store, "runner-a", t0()).await.unwrap();

    store
        .heartbeat(held.lease, t0() + Duration::seconds(50), lease())
        .await
        .unwrap();

    assert!(
        claim(&store, "runner-b", t0() + Duration::seconds(100))
            .await
            .is_none()
    );
    assert!(matches!(
        state(&store, id).await,
        TaskState::Running { lease_expires_at, .. }
            if lease_expires_at == t0() + Duration::seconds(110)
    ));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_result_is_stored_and_a_second_report_is_refused(pool: PgPool) {
    let store = PgTaskStore::new(pool);
    let id = enqueue(&store, task("one")).await;
    let held = claim(&store, "runner-a", t0()).await.unwrap();
    let output = Output::new("{\"findings\":[]}".to_owned()).unwrap();

    store.succeed(held.lease, &output).await.unwrap();
    let again = store
        .fail(held.lease, &Failure::new(FailureReason::Crashed, "x"))
        .await;

    assert_eq!(state(&store, id).await, TaskState::Succeeded { output });
    assert!(matches!(again, Err(TaskError::LeaseLost)));
    assert!(
        claim(&store, "runner-a", t0() + Duration::hours(1))
            .await
            .is_none()
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_reported_failure_is_final_and_never_retried(pool: PgPool) {
    let store = PgTaskStore::new(pool);
    let id = enqueue(&store, task("one")).await;
    let held = claim(&store, "runner-a", t0()).await.unwrap();
    let failure = Failure::new(FailureReason::Timeout, "provider timed out");

    store.fail(held.lease, &failure).await.unwrap();

    assert_eq!(state(&store, id).await, TaskState::Failed(failure));
    assert!(
        claim(&store, "runner-b", t0() + Duration::minutes(10))
            .await
            .is_none()
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_lease_that_expires_on_the_last_attempt_fails_the_task(pool: PgPool) {
    let store = PgTaskStore::new(pool);
    let id = enqueue(&store, task("one").with_max_attempts(2.try_into().unwrap())).await;
    claim(&store, "runner-a", t0()).await.unwrap();
    claim(&store, "runner-b", t0() + lease()).await.unwrap();
    let after = t0() + lease() + lease();

    let reclaimed = claim(&store, "runner-c", after).await;
    let expired = store.expire_overdue(after).await.unwrap();

    assert!(reclaimed.is_none());
    assert_eq!(expired, 1);
    assert!(matches!(
        state(&store, id).await,
        TaskState::Failed(Failure {
            reason: FailureReason::LeaseExpired,
            ..
        })
    ));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_task_past_its_deadline_is_never_claimed_and_is_failed(pool: PgPool) {
    let store = PgTaskStore::new(pool);
    let id = enqueue(&store, task("one")).await;
    let late = t0() + Duration::hours(1);

    let claimed = claim(&store, "runner-a", late).await;
    let expired = store.expire_overdue(late).await.unwrap();

    assert!(claimed.is_none());
    assert_eq!(expired, 1);
    assert!(matches!(
        state(&store, id).await,
        TaskState::Failed(Failure {
            reason: FailureReason::DeadlineExceeded,
            ..
        })
    ));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_running_task_cannot_heartbeat_past_its_deadline(pool: PgPool) {
    let store = PgTaskStore::new(pool);
    enqueue(&store, task("one")).await;
    let held = claim(&store, "runner-a", t0() + Duration::minutes(59))
        .await
        .unwrap();
    let late = t0() + Duration::hours(1);

    let beat = store.heartbeat(held.lease, late, lease()).await;
    let expired = store.expire_overdue(late + lease()).await.unwrap();

    assert!(matches!(beat, Err(TaskError::LeaseLost)));
    assert_eq!(expired, 1);
}
