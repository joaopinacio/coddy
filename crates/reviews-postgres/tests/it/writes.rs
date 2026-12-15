use reviews::domain::{AgentFailure, InconclusiveReason, ReviewError, ReviewStatus, RoundId};
use reviews::ports::{FailedExecution, ReviewWriter, Verdict};
use sqlx::PgPool;
use time::Duration;

use crate::support::{
    completion, execution, finding, request, request_in, sha, started, store, t0,
};

#[sqlx::test(migrations = "../../migrations")]
async fn a_repeated_head_sha_never_creates_a_second_review(pool: PgPool) {
    let store = store(&pool);

    let first = store.open(&request(1, 'a'), t0()).await.unwrap();
    let again = store
        .open(&request(1, 'a'), t0() + Duration::minutes(5))
        .await
        .unwrap();

    assert!(first.created);
    assert!(!again.created);
    assert_eq!(first.review.id, again.review.id);
    assert_eq!(again.review.created_at, t0());
    assert_eq!(first.review.status, ReviewStatus::Queued);
    assert!(first.review.shadow);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM reviews")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_head_sha_or_pull_request_creates_another_review(pool: PgPool) {
    let store = store(&pool);

    let first = store.open(&request(1, 'a'), t0()).await.unwrap();
    let second = store.open(&request(1, 'c'), t0()).await.unwrap();
    let other_pull = store.open(&request(2, 'a'), t0()).await.unwrap();
    let other_repository = store
        .open(&request_in(8, "octocat", "world", 1, 'a'), t0())
        .await
        .unwrap();

    assert!(second.created && other_pull.created && other_repository.created);
    let ids = [
        first.review.id,
        second.review.id,
        other_pull.review.id,
        other_repository.review.id,
    ];
    assert_eq!(
        ids.iter().collect::<std::collections::HashSet<_>>().len(),
        4
    );
    assert_eq!(second.review.head.sha.as_str(), sha('c'));
    assert_eq!(second.review.base.sha.as_str(), sha('b'));
    assert_eq!(second.review.head.name, "feature");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_database_refuses_a_review_that_is_not_shadow_or_an_inconclusive_one_without_reason(
    pool: PgPool,
) {
    let store = store(&pool);
    store.open(&request(1, 'a'), t0()).await.unwrap();

    let not_shadow = sqlx::query("UPDATE reviews SET shadow = false")
        .execute(&pool)
        .await;
    let no_reason = sqlx::query("UPDATE reviews SET status = 'inconclusive', completed_at = now()")
        .execute(&pool)
        .await;
    let completed_early = sqlx::query("UPDATE reviews SET status = 'completed'")
        .execute(&pool)
        .await;

    assert!(not_shadow.is_err());
    assert!(no_reason.is_err());
    assert!(completed_early.is_err());
}

#[sqlx::test(migrations = "../../migrations")]
async fn starting_a_round_runs_the_review_and_a_second_start_is_stale(pool: PgPool) {
    let store = store(&pool);
    let started = started(&store, &request(1, 'a')).await;

    let detail = reviews::ports::ReviewStore::get(&store, started.review)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(detail.review.status, ReviewStatus::Running);
    assert_eq!(
        detail.review.merge_base.as_ref().unwrap().as_str(),
        sha('e')
    );
    assert_eq!(detail.rounds.len(), 1);
    assert_eq!(detail.rounds[0].number, 1);
    assert_eq!(detail.rounds[0].executions.len(), 1);
    assert_eq!(detail.rounds[0].executions[0].attempt, 1);
    assert_eq!(detail.rounds[0].executions[0].task.0, 11);
    assert_eq!(detail.rounds[0].executions[0].prompt_id, "review-finder-v1");
    let again = store
        .start_round(
            &reviews::ports::StartRound {
                review: started.review,
                merge_base: reviews::domain::Sha::parse(&sha('f')).unwrap(),
                snapshot_path: "/snapshots/two".to_owned(),
                first: execution(1, 12),
            },
            t0(),
        )
        .await;
    assert!(matches!(again, Err(ReviewError::Stale)), "{again:?}");
    let rounds: i64 = sqlx::query_scalar("SELECT count(*) FROM review_rounds")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rounds, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn completing_stores_findings_usage_and_the_invalid_count_in_one_step(pool: PgPool) {
    let store = store(&pool);
    let started = started(&store, &request(1, 'a')).await;
    let done = t0() + Duration::minutes(2);

    store
        .complete(
            &completion(&started, vec![finding(3, "first"), finding(9, "second")]),
            done,
        )
        .await
        .unwrap();

    let detail = reviews::ports::ReviewStore::get(&store, started.review)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.review.status, ReviewStatus::Completed);
    assert_eq!(detail.review.completed_at, Some(done));
    let round = &detail.rounds[0];
    assert_eq!(round.concluded_at, Some(done));
    assert_eq!(round.summary.as_deref(), Some("adds things"));
    let titles: Vec<_> = round.findings.iter().map(|f| f.title.as_str()).collect();
    assert_eq!(titles, ["first", "second"]);
    assert_eq!(round.findings[0], finding(3, "first"));
    let execution = &round.executions[0];
    assert_eq!(execution.state, reviews::domain::ExecutionState::Succeeded);
    assert_eq!(execution.invalid_findings, 2);
    assert_eq!(execution.model.as_deref(), Some("claude-test"));
    assert_eq!(execution.usage.input_tokens, 100);
    assert_eq!(execution.usage.output_tokens, 50);
    assert_eq!(execution.usage.cache_creation_input_tokens, 7);
    assert_eq!(execution.usage.cache_read_input_tokens, 9);
    assert_eq!(execution.cost_usd, Some(0.125));
    assert_eq!(execution.duration_ms, Some(4200));
    assert_eq!(execution.turns, Some(6));
    assert_eq!(execution.finished_at, Some(done));
}

#[sqlx::test(migrations = "../../migrations")]
async fn completing_twice_is_stale_and_stores_nothing_more(pool: PgPool) {
    let store = store(&pool);
    let started = started(&store, &request(1, 'a')).await;
    store
        .complete(&completion(&started, vec![finding(3, "first")]), t0())
        .await
        .unwrap();

    let again = store
        .complete(&completion(&started, vec![finding(5, "other")]), t0())
        .await;

    assert!(matches!(again, Err(ReviewError::Stale)), "{again:?}");
    let findings: i64 = sqlx::query_scalar("SELECT count(*) FROM findings")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(findings, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failure_that_ends_the_review_makes_it_inconclusive_with_the_reason(pool: PgPool) {
    let store = store(&pool);
    let started = started(&store, &request(1, 'a')).await;
    let now = t0() + Duration::minutes(1);

    store
        .fail_execution(
            &FailedExecution {
                review: started.review,
                round: started.round,
                execution: started.execution,
                failure: AgentFailure::AuthFailed,
                detail: Some("token revoked".to_owned()),
                verdict: Verdict::Conclude(InconclusiveReason::Agent(AgentFailure::AuthFailed)),
            },
            now,
        )
        .await
        .unwrap();

    let detail = reviews::ports::ReviewStore::get(&store, started.review)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        detail.review.status,
        ReviewStatus::Inconclusive(InconclusiveReason::Agent(AgentFailure::AuthFailed))
    );
    assert_eq!(detail.review.completed_at, Some(now));
    assert!(detail.rounds[0].findings.is_empty());
    let execution = &detail.rounds[0].executions[0];
    assert_eq!(
        execution.state,
        reviews::domain::ExecutionState::Failed(AgentFailure::AuthFailed)
    );
    assert_eq!(execution.failure_detail.as_deref(), Some("token revoked"));
    let again = store
        .fail_execution(
            &FailedExecution {
                review: started.review,
                round: started.round,
                execution: started.execution,
                failure: AgentFailure::Crashed,
                detail: None,
                verdict: Verdict::Conclude(InconclusiveReason::Agent(AgentFailure::Crashed)),
            },
            now,
        )
        .await;
    assert!(matches!(again, Err(ReviewError::Stale)), "{again:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_retry_waits_for_its_time_then_adds_a_second_attempt(pool: PgPool) {
    let store = store(&pool);
    let started = started(&store, &request(1, 'a')).await;
    let retry_at = t0() + Duration::minutes(5);
    store
        .fail_execution(
            &FailedExecution {
                review: started.review,
                round: started.round,
                execution: started.execution,
                failure: AgentFailure::RateLimited,
                detail: None,
                verdict: Verdict::RetryAt(retry_at),
            },
            t0(),
        )
        .await
        .unwrap();

    assert!(
        store
            .due_retries(t0() + Duration::minutes(4), 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(store.running_executions(10).await.unwrap().is_empty());
    let due = store.due_retries(retry_at, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].next_attempt, 2);
    assert_eq!(due[0].snapshot_path, "/snapshots/one");
    assert_eq!(due[0].review, started.review);

    store
        .start_attempt(due[0].round, &execution(2, 12), retry_at)
        .await
        .unwrap();

    assert!(store.due_retries(retry_at, 10).await.unwrap().is_empty());
    let running = store.running_executions(10).await.unwrap();
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].attempt, 2);
    assert_eq!(running[0].task.0, 12);
    let detail = reviews::ports::ReviewStore::get(&store, started.review)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.review.status, ReviewStatus::Running);
    assert_eq!(detail.rounds[0].executions.len(), 2);
    let again = store
        .start_attempt(due[0].round, &execution(3, 13), retry_at)
        .await;
    assert!(matches!(again, Err(ReviewError::Stale)), "{again:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn concluding_a_queued_review_makes_it_inconclusive_once(pool: PgPool) {
    let store = store(&pool);
    let review = store.open(&request(1, 'a'), t0()).await.unwrap().review.id;

    store
        .conclude(review, InconclusiveReason::SnapshotTooLarge, t0())
        .await
        .unwrap();
    let again = store
        .conclude(review, InconclusiveReason::Internal, t0())
        .await;

    assert!(matches!(again, Err(ReviewError::Stale)), "{again:?}");
    let detail = reviews::ports::ReviewStore::get(&store, review)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        detail.review.status,
        ReviewStatus::Inconclusive(InconclusiveReason::SnapshotTooLarge)
    );
    assert!(detail.rounds.is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_concluded_round_keeps_its_snapshot_listed_until_it_is_removed(pool: PgPool) {
    let store = store(&pool);
    let finished = started(&store, &request(1, 'a')).await;
    let running = started(&store, &request(2, 'a')).await;
    store
        .complete(&completion(&finished, vec![]), t0())
        .await
        .unwrap();

    let listed = store.snapshots_to_remove(10).await.unwrap();

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].round, finished.round);
    assert_ne!(listed[0].round, running.round);
    assert_eq!(listed[0].spec.owner.as_str(), "octocat");
    assert_eq!(listed[0].spec.name.as_str(), "hello");
    assert_eq!(listed[0].spec.base.as_str(), sha('b'));
    assert_eq!(listed[0].spec.head.as_str(), sha('a'));
    store.snapshot_removed(finished.round).await.unwrap();
    assert!(store.snapshots_to_remove(10).await.unwrap().is_empty());
    let missing = store.snapshot_removed(RoundId(999_999)).await;
    assert!(matches!(missing, Err(ReviewError::Stale)), "{missing:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_inconclusive_round_is_also_listed_for_snapshot_removal(pool: PgPool) {
    let store = store(&pool);
    let started = started(&store, &request(1, 'a')).await;
    store
        .fail_execution(
            &FailedExecution {
                review: started.review,
                round: started.round,
                execution: started.execution,
                failure: AgentFailure::InvalidOutput,
                detail: None,
                verdict: Verdict::Conclude(InconclusiveReason::Agent(AgentFailure::InvalidOutput)),
            },
            t0(),
        )
        .await
        .unwrap();

    let listed = store.snapshots_to_remove(10).await.unwrap();

    assert_eq!(listed.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_old_queued_reviews_are_reported_as_stuck_oldest_first(pool: PgPool) {
    let store = store(&pool);
    let old_late = store
        .open(&request(2, 'a'), t0() + Duration::minutes(2))
        .await
        .unwrap()
        .review
        .id;
    let old = store.open(&request(1, 'a'), t0()).await.unwrap().review.id;
    store
        .open(&request(3, 'a'), t0() + Duration::minutes(30))
        .await
        .unwrap();
    let concluded = store.open(&request(4, 'a'), t0()).await.unwrap().review.id;
    store
        .conclude(concluded, InconclusiveReason::Internal, t0())
        .await
        .unwrap();
    started(&store, &request(5, 'a')).await;

    let stuck = store
        .stuck_queued(t0() + Duration::minutes(10), 10)
        .await
        .unwrap();

    let found: Vec<_> = stuck
        .iter()
        .map(|row| {
            (
                row.review,
                row.number.get(),
                row.repository.0,
                row.head.as_str().to_owned(),
            )
        })
        .collect();
    assert_eq!(found, [(old, 1, 7, sha('a')), (old_late, 2, 7, sha('a'))]);
}
