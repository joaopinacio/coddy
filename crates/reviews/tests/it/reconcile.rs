use reviews::domain::{AgentFailure, AgentProvider, InconclusiveReason, ReviewStatus, Severity};
use reviews::ports::{ReviewWriter, TaskStatus};
use time::Duration;

use crate::support::{
    ExecState, World, fabricated_finding, good_finding, request, succeeded, succeeded_by,
};

async fn running_world() -> World {
    let world = World::new();
    world
        .starter()
        .start(&request(1, 'a'), false)
        .await
        .unwrap();
    world
}

fn failed(failure: AgentFailure) -> TaskStatus {
    TaskStatus::Failed {
        failure,
        message: "boom".to_owned(),
    }
}

#[tokio::test]
async fn a_pending_task_changes_nothing() {
    let world = running_world().await;

    let report = world.reconciler(vec![]).tick().await;

    assert_eq!(report.completed + report.failed, 0);
    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Running);
}

#[tokio::test]
async fn a_valid_result_completes_the_review_with_its_findings_and_usage() {
    let world = running_world().await;
    world.agents.set(1, succeeded("ok"));

    let report = world.reconciler(vec![good_finding()]).tick().await;

    assert_eq!(report.completed, 1);
    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Completed);
    let rows = world.store.rows();
    assert_eq!(rows.findings.len(), 1);
    assert_eq!(rows.findings[0].1.severity, Severity::High);
    assert_eq!(rows.findings[0].1.line, 6);
    assert_eq!(rows.executions[0].state, ExecState::Succeeded);
    assert_eq!(rows.executions[0].invalid_findings, 0);
    assert_eq!(rows.executions[0].model.as_deref(), Some("test-model"));
    assert_eq!(rows.rounds[0].summary.as_deref(), Some("adds a query"));
}

#[tokio::test]
async fn fabricated_findings_are_dropped_and_counted_on_the_execution() {
    let world = running_world().await;
    world.agents.set(1, succeeded("ok"));

    world
        .reconciler(vec![
            fabricated_finding(),
            good_finding(),
            fabricated_finding(),
        ])
        .tick()
        .await;

    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Completed);
    let rows = world.store.rows();
    assert_eq!(rows.findings.len(), 1);
    assert_eq!(rows.findings[0].1.title, "SQL injection");
    assert_eq!(rows.executions[0].invalid_findings, 2);
}

#[tokio::test]
async fn a_result_that_cannot_be_parsed_is_inconclusive_never_completed() {
    let world = running_world().await;
    world.agents.set(1, succeeded("not json"));

    let report = world.reconciler(vec![good_finding()]).tick().await;

    assert_eq!(report.failed, 1);
    assert_eq!(
        world.store.status_of(1, 'a'),
        ReviewStatus::Inconclusive(InconclusiveReason::Agent(AgentFailure::InvalidOutput))
    );
    let rows = world.store.rows();
    assert!(rows.findings.is_empty());
    assert_eq!(
        rows.executions[0].state,
        ExecState::Failed(AgentFailure::InvalidOutput)
    );
    assert!(
        rows.executions[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("cannot read")
    );
}

#[tokio::test]
async fn an_unreadable_snapshot_makes_the_review_inconclusive() {
    let world = running_world().await;
    world.agents.set(1, succeeded("ok"));
    world.reader.break_it();

    world.reconciler(vec![good_finding()]).tick().await;

    assert_eq!(
        world.store.status_of(1, 'a'),
        ReviewStatus::Inconclusive(InconclusiveReason::Internal)
    );
    assert!(world.store.rows().findings.is_empty());
}

#[tokio::test]
async fn failures_that_never_get_better_are_inconclusive_immediately() {
    for failure in [
        AgentFailure::AuthFailed,
        AgentFailure::ProviderError,
        AgentFailure::OutputTooLarge,
        AgentFailure::DeadlineExceeded,
    ] {
        let world = running_world().await;
        world.agents.set(1, failed(failure));

        world.reconciler(vec![]).tick().await;

        assert_eq!(
            world.store.status_of(1, 'a'),
            ReviewStatus::Inconclusive(InconclusiveReason::Agent(failure)),
            "{}",
            failure.as_str()
        );
        assert_eq!(world.agents.jobs().len(), 1, "{}", failure.as_str());
    }
}

#[tokio::test]
async fn transient_failures_get_a_new_attempt_after_the_backoff() {
    for failure in [
        AgentFailure::Timeout,
        AgentFailure::RateLimited,
        AgentFailure::Overloaded,
        AgentFailure::LeaseExpired,
        AgentFailure::Crashed,
    ] {
        let world = running_world().await;
        let reconciler = world.reconciler(vec![]);
        world.agents.set(1, failed(failure));

        reconciler.tick().await;
        assert_eq!(
            world.store.status_of(1, 'a'),
            ReviewStatus::Running,
            "{}",
            failure.as_str()
        );
        assert_eq!(world.agents.jobs().len(), 1, "no retry before the backoff");

        world
            .clock
            .advance(world.settings.retry_delay(1) + Duration::seconds(1));
        let report = reconciler.tick().await;

        assert_eq!(report.retries_started, 1, "{}", failure.as_str());
        let jobs = world.agents.jobs();
        assert_eq!(jobs.len(), 2, "{}", failure.as_str());
        assert_eq!(jobs[1].key, "review:1:attempt:2");
        assert_eq!(jobs[1].snapshot_path, jobs[0].snapshot_path);
        assert_eq!(
            jobs[1].deadline,
            world.clock.current() + world.settings.agent_deadline
        );
        let rows = world.store.rows();
        assert_eq!(rows.executions.len(), 2);
        assert_eq!(rows.executions[0].state, ExecState::Failed(failure));
        assert_eq!(rows.executions[1].state, ExecState::Running);
        assert_eq!(rows.executions[1].attempt, 2);
    }
}

#[tokio::test]
async fn a_retry_that_succeeds_completes_the_review() {
    let world = running_world().await;
    let reconciler = world.reconciler(vec![good_finding()]);
    world.agents.set(1, failed(AgentFailure::RateLimited));
    reconciler.tick().await;
    world.clock.advance(Duration::hours(1));
    reconciler.tick().await;
    world.agents.set(2, succeeded("ok"));

    reconciler.tick().await;

    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Completed);
    assert_eq!(world.store.rows().findings.len(), 1);
}

#[tokio::test]
async fn the_attempt_cap_turns_a_transient_failure_into_inconclusive_with_its_reason() {
    let world = running_world().await;
    let reconciler = world.reconciler(vec![]);
    let cap = world.settings.max_attempts.get();
    for attempt in 1..=cap {
        world
            .agents
            .set(i64::from(attempt), failed(AgentFailure::Overloaded));
        reconciler.tick().await;
        world.clock.advance(Duration::hours(1));
        reconciler.tick().await;
    }

    assert_eq!(
        world.store.status_of(1, 'a'),
        ReviewStatus::Inconclusive(InconclusiveReason::Agent(AgentFailure::Overloaded))
    );
    assert_eq!(world.agents.jobs().len(), cap as usize);
    assert!(world.store.rows().findings.is_empty());
}

#[tokio::test]
async fn a_task_that_disappeared_is_treated_as_a_crash() {
    let world = running_world().await;
    world.agents.set(1, TaskStatus::Missing);

    world.reconciler(vec![]).tick().await;

    let rows = world.store.rows();
    assert_eq!(
        rows.executions[0].state,
        ExecState::Failed(AgentFailure::Crashed)
    );
}

#[tokio::test]
async fn the_snapshot_is_removed_after_success_and_after_failure_and_only_once() {
    for status in [
        succeeded("ok"),
        failed(AgentFailure::AuthFailed),
        succeeded("garbage"),
    ] {
        let world = running_world().await;
        world.agents.set(1, status);
        let reconciler = world.reconciler(vec![good_finding()]);

        let report = reconciler.tick().await;
        reconciler.tick().await;

        assert_eq!(report.snapshots_removed, 1);
        assert_eq!(world.snapshots.removed(), 1);
    }
}

#[tokio::test]
async fn the_snapshot_is_kept_while_a_retry_may_still_need_it() {
    let world = running_world().await;
    let reconciler = world.reconciler(vec![]);
    world.agents.set(1, failed(AgentFailure::Timeout));

    reconciler.tick().await;

    assert_eq!(world.snapshots.removed(), 0);
}

#[tokio::test]
async fn a_failed_snapshot_removal_is_retried_on_the_next_tick() {
    let world = running_world().await;
    world.agents.set(1, succeeded("ok"));
    let reconciler = world.reconciler(vec![]);
    *world.snapshots.remove_fails.lock().unwrap() = true;

    let first = reconciler.tick().await;
    assert_eq!(first.errors, 1);
    assert_eq!(world.snapshots.removed(), 0);

    *world.snapshots.remove_fails.lock().unwrap() = false;
    let second = reconciler.tick().await;

    assert_eq!(second.snapshots_removed, 1);
    assert_eq!(world.snapshots.removed(), 1);
}

#[tokio::test]
async fn ticking_again_after_a_review_ended_changes_nothing() {
    let world = running_world().await;
    world.agents.set(1, succeeded("ok"));
    let reconciler = world.reconciler(vec![good_finding()]);
    reconciler.tick().await;

    let report = reconciler.tick().await;

    assert_eq!(report, reviews::reconcile::TickReport::default());
    assert_eq!(world.store.rows().findings.len(), 1);
}

fn minutes(count: i64) -> Duration {
    Duration::minutes(count)
}

#[tokio::test]
async fn a_review_queued_past_the_limit_with_no_live_job_becomes_inconclusive() {
    let world = World::new();
    world
        .store
        .open(&request(1, 'a'), world.clock.current())
        .await
        .unwrap();
    world.clock.advance(world.settings.stuck_after + minutes(1));

    let report = world.reconciler(vec![]).tick().await;

    assert_eq!(report.stuck_concluded, 1);
    assert_eq!(
        world.store.status_of(1, 'a'),
        ReviewStatus::Inconclusive(InconclusiveReason::Internal)
    );
    assert!(world.store.rows().reviews[0].completed_at.is_some());
}

#[tokio::test]
async fn a_review_queued_for_less_than_the_limit_is_left_alone() {
    let world = World::new();
    world
        .store
        .open(&request(1, 'a'), world.clock.current())
        .await
        .unwrap();
    world.clock.advance(world.settings.stuck_after - minutes(1));

    let report = world.reconciler(vec![]).tick().await;

    assert_eq!(report.stuck_concluded, 0);
    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Queued);
}

#[tokio::test]
async fn a_stale_queued_review_with_a_live_job_is_left_alone() {
    let world = World::new();
    let opened = world
        .store
        .open(&request(1, 'a'), world.clock.current())
        .await
        .unwrap();
    world.jobs.keep_alive(opened.review.id);
    world.clock.advance(world.settings.stuck_after + minutes(1));

    let report = world.reconciler(vec![]).tick().await;

    assert_eq!(report.stuck_concluded, 0);
    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Queued);
}

#[tokio::test]
async fn a_running_review_is_never_swept_however_old() {
    let world = running_world().await;
    world
        .clock
        .advance(world.settings.stuck_after + minutes(60));

    let report = world.reconciler(vec![]).tick().await;

    assert_eq!(report.stuck_concluded, 0);
    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Running);
}

#[tokio::test]
async fn an_unreachable_job_queue_leaves_the_review_queued_and_counts_an_error() {
    let world = World::new();
    world
        .store
        .open(&request(1, 'a'), world.clock.current())
        .await
        .unwrap();
    *world.jobs.down.lock().unwrap() = true;
    world.clock.advance(world.settings.stuck_after + minutes(1));

    let report = world.reconciler(vec![]).tick().await;

    assert_eq!(report.errors, 1);
    assert_eq!(world.store.status_of(1, 'a'), ReviewStatus::Queued);
}

#[tokio::test]
async fn the_output_is_parsed_for_the_provider_that_produced_it() {
    let world = running_world().await;
    world
        .agents
        .set(1, succeeded_by("ok", AgentProvider::Cursor));

    world.reconciler(vec![good_finding()]).tick().await;

    assert_eq!(*world.parsed.lock().unwrap(), vec![AgentProvider::Cursor]);
}

#[tokio::test]
async fn a_retry_goes_to_the_configured_provider() {
    let mut world = running_world().await;
    world.settings.provider = AgentProvider::Cursor;
    world.agents.set(1, failed(AgentFailure::RateLimited));
    world.reconciler(vec![]).tick().await;
    world
        .clock
        .advance(world.settings.retry_delay(1) + Duration::seconds(1));

    world.reconciler(vec![]).tick().await;

    let jobs = world.agents.jobs();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].provider, AgentProvider::Claude);
    assert_eq!(jobs[1].provider, AgentProvider::Cursor);
}
