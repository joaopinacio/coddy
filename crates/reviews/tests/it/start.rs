use reviews::domain::{AgentFailure, AgentProvider, InconclusiveReason, ReviewId, ReviewStatus};
use reviews::start::Started;

use crate::support::{FakeCache, FakeSnapshots, PROMPT, SNAPSHOT_PATH, World, request, sha};

#[tokio::test]
async fn a_review_snapshots_the_pull_request_and_queues_one_agent_task() {
    let world = World::new();

    let started = world
        .starter()
        .start(&request(1, 'a'), false)
        .await
        .unwrap();

    assert_eq!(started, Started::Launched(ReviewId(1)));
    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Running);
    let jobs = world.agents.jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].key, "review:1:attempt:1");
    assert_eq!(jobs[0].snapshot_path, SNAPSHOT_PATH);
    assert_eq!(jobs[0].prompt_id, PROMPT);
    assert_eq!(
        jobs[0].deadline,
        world.clock.current() + world.settings.agent_deadline
    );
    let rows = world.store.rows();
    assert_eq!(
        rows.reviews[0].merge_base.as_ref().unwrap().as_str(),
        sha('e')
    );
    assert_eq!(rows.rounds.len(), 1);
    assert_eq!(rows.rounds[0].snapshot_path, SNAPSHOT_PATH);
    assert_eq!(rows.executions.len(), 1);
    assert_eq!(rows.executions[0].attempt, 1);
    assert_eq!(rows.executions[0].prompt_id, PROMPT);
}

#[tokio::test]
async fn starting_the_same_head_again_never_creates_a_second_review_or_task() {
    let world = World::new();
    let starter = world.starter();
    starter.start(&request(1, 'a'), false).await.unwrap();

    let again = starter.start(&request(1, 'a'), false).await.unwrap();

    assert_eq!(again, Started::Skipped(ReviewStatus::Running));
    assert_eq!(world.store.review_count(), 1);
    assert_eq!(world.agents.jobs().len(), 1);
    assert_eq!(world.snapshots.created(), 1);
}

#[tokio::test]
async fn a_new_head_sha_creates_a_second_review() {
    let world = World::with(FakeCache::with(&['a', 'b', 'c']), FakeSnapshots::default());
    let starter = world.starter();

    starter.start(&request(1, 'a'), false).await.unwrap();
    starter.start(&request(1, 'c'), false).await.unwrap();

    assert_eq!(world.store.review_count(), 2);
    let keys: Vec<_> = world.agents.jobs().into_iter().map(|job| job.key).collect();
    assert_eq!(keys, ["review:1:attempt:1", "review:2:attempt:1"]);
}

#[tokio::test]
async fn present_commits_are_not_fetched_and_missing_ones_are() {
    let present = World::new();
    present
        .starter()
        .start(&request(1, 'a'), false)
        .await
        .unwrap();
    assert_eq!(present.cache.syncs(), 0);

    let missing = World::with(FakeCache::with(&['b']), FakeSnapshots::default());
    missing
        .starter()
        .start(&request(1, 'a'), false)
        .await
        .unwrap();
    assert_eq!(missing.cache.syncs(), 1);
}

#[tokio::test]
async fn a_missing_commit_in_the_snapshot_syncs_and_retries_once() {
    let world = World::with(
        FakeCache::with(&['a', 'b']),
        FakeSnapshots::failing(&["missing_commit"]),
    );

    let started = world
        .starter()
        .start(&request(1, 'a'), false)
        .await
        .unwrap();

    assert_eq!(started, Started::Launched(ReviewId(1)));
    assert_eq!(world.cache.syncs(), 1);
    assert_eq!(world.snapshots.created(), 1);
}

#[tokio::test]
async fn a_commit_still_missing_after_the_retry_is_inconclusive() {
    let world = World::with(
        FakeCache::with(&['a', 'b']),
        FakeSnapshots::failing(&["missing_commit", "missing_commit"]),
    );

    let started = world
        .starter()
        .start(&request(1, 'a'), false)
        .await
        .unwrap();

    assert_eq!(
        started,
        Started::Inconclusive(InconclusiveReason::CommitUnavailable)
    );
    assert_eq!(
        world.store.status_of(1, 'a'),
        ReviewStatus::Inconclusive(InconclusiveReason::CommitUnavailable)
    );
    assert!(world.agents.jobs().is_empty());
    assert_eq!(world.cache.syncs(), 1);
}

#[tokio::test]
async fn a_snapshot_that_is_too_large_or_has_no_merge_base_is_inconclusive_without_a_task() {
    for (error, reason) in [
        ("too_large", InconclusiveReason::SnapshotTooLarge),
        ("no_merge_base", InconclusiveReason::NoMergeBase),
    ] {
        let world = World::with(
            FakeCache::with(&['a', 'b']),
            FakeSnapshots::failing(&[error]),
        );

        let started = world
            .starter()
            .start(&request(1, 'a'), false)
            .await
            .unwrap();

        assert_eq!(started, Started::Inconclusive(reason), "{error}");
        assert_eq!(
            world.store.status_of(1, 'a'),
            ReviewStatus::Inconclusive(reason)
        );
        assert!(world.agents.jobs().is_empty(), "{error}");
        assert_eq!(world.store.rows().findings.len(), 0);
    }
}

#[tokio::test]
async fn an_inconclusive_review_is_not_started_again_by_a_repeated_job() {
    let world = World::with(
        FakeCache::with(&['a', 'b']),
        FakeSnapshots::failing(&["too_large"]),
    );
    let starter = world.starter();
    starter.start(&request(1, 'a'), false).await.unwrap();

    let again = starter.start(&request(1, 'a'), false).await.unwrap();

    assert_eq!(
        again,
        Started::Skipped(ReviewStatus::Inconclusive(
            InconclusiveReason::SnapshotTooLarge
        ))
    );
    assert_eq!(world.snapshots.created(), 0);
}

#[tokio::test]
async fn a_repository_the_cache_cannot_reach_is_inconclusive_at_once() {
    let world = World::with(FakeCache::default(), FakeSnapshots::default());
    *world.cache.gone.lock().unwrap() = true;

    let started = world
        .starter()
        .start(&request(1, 'a'), false)
        .await
        .unwrap();

    assert_eq!(
        started,
        Started::Inconclusive(InconclusiveReason::CommitUnavailable)
    );
}

#[tokio::test]
async fn a_transient_failure_is_retried_until_the_last_attempt_then_inconclusive() {
    let world = World::with(
        FakeCache::with(&['a', 'b']),
        FakeSnapshots::failing(&["disk full", "disk full"]),
    );
    let starter = world.starter();

    let first = starter.start(&request(1, 'a'), false).await;
    assert!(first.is_err());
    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Queued);

    let last = starter.start(&request(1, 'a'), true).await.unwrap();
    assert_eq!(last, Started::Inconclusive(InconclusiveReason::Internal));
    assert_eq!(
        world.store.status_of(1, 'a'),
        ReviewStatus::Inconclusive(InconclusiveReason::Internal)
    );
}

#[tokio::test]
async fn a_failed_task_submit_leaves_the_review_queued_and_a_retry_completes_it() {
    let world = World::new();
    *world.agents.submit_fails.lock().unwrap() = true;
    let starter = world.starter();

    assert!(starter.start(&request(1, 'a'), false).await.is_err());
    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Queued);
    assert!(world.store.rows().rounds.is_empty());

    *world.agents.submit_fails.lock().unwrap() = false;
    let started = starter.start(&request(1, 'a'), false).await.unwrap();

    assert_eq!(started, Started::Launched(ReviewId(1)));
    assert_eq!(world.agents.jobs().len(), 1);
    let _ = AgentFailure::Timeout;
}

#[tokio::test]
async fn the_task_is_queued_for_the_configured_provider_and_defaults_to_claude() {
    let default = World::new();
    let mut cursor = World::new();
    cursor.settings.provider = AgentProvider::Cursor;

    default
        .starter()
        .start(&request(1, 'a'), false)
        .await
        .unwrap();
    cursor
        .starter()
        .start(&request(1, 'a'), false)
        .await
        .unwrap();

    assert_eq!(default.agents.jobs()[0].provider, AgentProvider::Claude);
    assert_eq!(cursor.agents.jobs()[0].provider, AgentProvider::Cursor);
}
